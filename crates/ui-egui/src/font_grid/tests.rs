use super::*;
use craft_font_manager::store::{Call, FakeStore};

/// Installs Abel from the grid into a fake store in a folder named for `name`, after `prepare`
/// sets the store up, and returns the store and the job's result.
/// The fake writes a family to a folder named for the family (`Abel`), while the store writes it
/// to the family's index folder (`abel`). With `in_store_folder`, that folder is made while the
/// install is running, so the store lists it only once the install has started; without it, the
/// store holds no folder for the family.
fn install_abel(name: &str, in_store_folder: bool, prepare: impl FnOnce(&FakeStore)) -> (Arc<FakeStore>, Result<Installed, String>) {
    let dir = std::env::temp_dir().join(format!("font-grid-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let index = craft_font_manager::index::bundled().unwrap();
    let abel = index.family("Abel").unwrap().clone();
    let files = abel.files.iter().map(|f| (f.path.clone(), epaint_default_fonts::UBUNTU_LIGHT.to_vec())).collect();
    let fake = Arc::new(FakeStore::new(&dir, files));
    fake.allow_downloads(true).unwrap();
    prepare(&fake);
    let store: Arc<dyn Installer> = fake.clone();
    let mut grid = FontGrid { index: Some(Arc::new(index)), ..FontGrid::default() };
    let item = LibraryFamily {
        family: abel.family.clone(),
        source_id: abel.source.clone(),
        script: String::new(),
        category: String::new(),
        styles_count: abel.files.len(),
        variable: false,
        source: String::new(),
        installed: false,
        favourite: false,
    };
    if in_store_folder {
        fake.hold();
    }
    grid.start(&item, &store, &egui::Context::default());
    if in_store_folder {
        // The held download waits inside the install, so the folder appears after the install began.
        while !fake.calls().iter().any(|call| matches!(call, Call::Install(_))) {
            std::thread::yield_now();
        }
        std::fs::create_dir_all(dir.join(abel.dir())).unwrap();
        fake.release();
    }
    let (_, rx) = grid.job.take().unwrap();
    let result = rx.recv().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    (fake, result)
}

#[test]
fn an_install_from_the_grid_makes_the_family_available_to_all_apps() {
    let (fake, result) = install_abel("share", true, |_| {});
    assert_eq!(result, Ok(Installed::Done));
    assert!(fake.is_available_to_all("Abel", &[]), "the grid's install skipped the copy into the OS font folder");
}

#[test]
fn an_install_whose_folder_is_gone_shares_nothing() {
    let (fake, result) = install_abel("gone", false, |_| {});
    assert_eq!(result, Ok(Installed::Gone), "sharing ran without the installed source's folder");
    assert_eq!(fake.available_to_all_choice("Abel", &[]), None, "the sharing choice was recorded for a family of the same name");
    assert!(!fake.is_available_to_all("Abel", &[]), "a family of the same name was copied into the OS font folder");
}

#[test]
fn a_refused_copy_from_the_grid_is_reported() {
    let (fake, result) = install_abel("refused", true, |fake| {
        let conflict = craft_font_manager::store::Conflict { postscript: Some("Abel-Regular".into()), path: "/fonts/Abel-Regular.ttf".into() };
        fake.refuse_next(vec![conflict]);
    });
    assert_eq!(result, Ok(Installed::CopyRefused), "the refused copy was not reported");
    assert!(!fake.is_available_to_all("Abel", &[]));
}

#[test]
fn a_new_install_clears_the_last_notice() {
    let dir = std::env::temp_dir().join(format!("font-grid-notice-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let index = craft_font_manager::index::bundled().unwrap();
    let abel = index.family("Abel").unwrap().clone();
    let files = abel.files.iter().map(|f| (f.path.clone(), epaint_default_fonts::UBUNTU_LIGHT.to_vec())).collect();
    let fake = Arc::new(FakeStore::new(&dir, files));
    fake.allow_downloads(true).unwrap();
    fake.hold();
    let store: Arc<dyn Installer> = fake.clone();
    let refused = tl!("Installed for the Craft apps only: the copy into the system font folder was refused").to_owned();
    let mut grid = FontGrid { index: Some(Arc::new(index)), message: Some(refused), ..FontGrid::default() };
    let item = LibraryFamily {
        family: abel.family.clone(),
        source_id: abel.source.clone(),
        script: String::new(),
        category: String::new(),
        styles_count: abel.files.len(),
        variable: false,
        source: String::new(),
        installed: false,
        favourite: false,
    };
    grid.start(&item, &store, &egui::Context::default());
    let message = grid.message.clone();
    fake.release();
    if let Some((_, rx)) = grid.job.take() {
        let _ = rx.recv();
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(message, None, "the earlier notice stayed while the next install ran");
}

#[test]
fn sharing_targets_the_folder_of_the_installed_source() {
    let root = std::path::PathBuf::from("store");
    let families = vec![
        ("Abel".to_owned(), vec![root.join("first").join("abel")]),
        ("Abel".to_owned(), vec![root.join("second").join("abel")]),
        ("Abril".to_owned(), vec![root.join("abril")]),
    ];
    assert_eq!(store_folder(families.clone(), "second/abel"), vec![root.join("second").join("abel")]);
    assert_eq!(store_folder(families, "first/abel"), vec![root.join("first").join("abel")]);
    let families = vec![("Abel".to_owned(), vec![root.join("custom").join("abel")]), ("Abel".to_owned(), vec![root.join("abel")])];
    assert_eq!(store_folder(families, "abel"), vec![root.join("abel")], "a folder of another source ending in the same path was shared");
}

#[test]
fn script_and_language_chips_use_display_names_from_the_index() {
    let index = Arc::new(craft_font_manager::index::bundled().unwrap());
    let (script_id, script_name) = index
        .scripts()
        .iter()
        .find(|s| s.id != s.name)
        .map(|s| (s.id.clone(), s.name.clone()))
        .expect("index has a script whose id differs from its name");
    let (lang_id, lang_name) = index
        .languages()
        .iter()
        .find(|l| l.id != l.name)
        .map(|l| (l.id.clone(), l.name.clone()))
        .expect("index has a language whose id differs from its name");
    let grid = FontGrid { index: Some(index), script: script_id, language: lang_id, ..FontGrid::default() };
    assert_eq!(grid.script_label(), script_name);
    assert_eq!(grid.language_label(), lang_name);
}

/// Waits for `done`. A wait with no end would hang the run, so this fails with `what` when `done`
/// has not happened after a long while.
fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !done() {
        assert!(std::time::Instant::now() < deadline, "{what}");
        std::thread::yield_now();
    }
}

/// The page is drawn on the UI thread, where a catalog lookup waits for the whole first scan of
/// the installed fonts. The page leaves that scan to its thread and takes the result in after.
#[test]
fn the_page_takes_in_the_installed_fonts_only_once_their_first_scan_has_ended() {
    use craft_font_manager::store::NoStore;
    let root = std::env::temp_dir().join(format!("font-grid-first-scan-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let env = craft_font_manager::FontEnv { os: craft_font_manager::craft_font_catalog::Os::Unix, root: root.clone(), ..Default::default() };
    let catalog = Arc::new(Catalog::new(env));
    let store: Arc<dyn Installer> = Arc::new(NoStore);
    let mut grid = FontGrid { initialized: true, ..FontGrid::default() };

    grid.refresh(&catalog, &store);
    assert!(grid.installed_generation.is_none(), "the page waited for the first scan");

    // Nothing but that refresh started a scan, so the catalog gets ready only if it did.
    wait_until("the refresh did not start the scan, or the scan never ended", || catalog.is_ready());
    assert!(!grid.warm(), "a scan that ended since the last refresh is not taken in yet: the page still has it to mark");
    grid.refresh(&catalog, &store);
    assert!(grid.installed_generation.is_some(), "the page never took in the finished scan");
    assert!(grid.warm());
    let _ = std::fs::remove_dir_all(&root);
}

/// Reading the indexes takes long enough to freeze a frame, so the page leaves it to a thread:
/// a frame drawn while the read runs shows no fonts yet, and the frame after it ends takes them in.
/// That holds when the scan of the installed fonts ends first: the installed fonts alone would
/// look like the whole library.
#[test]
fn the_page_takes_in_the_indexes_once_their_read_has_ended() {
    use craft_font_manager::store::NoStore;
    let root = std::env::temp_dir().join(format!("font-grid-index-read-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let env = craft_font_manager::FontEnv { os: craft_font_manager::craft_font_catalog::Os::Unix, root: root.clone(), ..Default::default() };
    let catalog = Arc::new(Catalog::new(env));
    let store: Arc<dyn Installer> = Arc::new(NoStore);
    // A read that is still running: the test holds the end its thread would send on.
    let (read, job) = mpsc::channel();
    let mut grid = FontGrid { initialized: true, index_job: Some(job), ..FontGrid::default() };

    grid.refresh(&catalog, &store);
    assert!(grid.index.is_none() && grid.index_job.is_some(), "the page did not wait for the running read");
    assert!(!grid.warm());

    catalog.scan_in_background();
    wait_until("the scan of the installed fonts never ended", || catalog.is_ready());
    grid.refresh(&catalog, &store);
    assert!(grid.installed_generation.is_none() && !grid.warm(), "the page took the installed fonts in before the indexes");

    read.send(Ok(craft_font_manager::index::bundled().unwrap())).unwrap();
    wait_until("the page never took in the indexes", || {
        grid.warm_up(&catalog, &store);
        grid.warm()
    });
    assert!(grid.index.is_some() && !grid.families.is_empty(), "the page never took in the indexes");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_preview_still_being_fetched_outlasts_a_font_change() {
    let (fetching, shown) = ("library-preview/Abel".to_string(), "library-preview/Lato".to_string());
    let mut grid = FontGrid::default();
    let preview = PreviewKey::new(&"a".repeat(64), Instance::List, Subset::Ascii).unwrap();
    grid.pending_previews.insert(preview.clone(), fetching.clone());
    grid.preview_fonts.ask(&fetching);
    grid.preview_fonts.hold(&shown, 32, 1);
    grid.fonts_replaced();
    assert_eq!(grid.pending_previews.get(&preview), Some(&fetching), "its result would be thrown away when it arrives");
    assert!(!grid.preview_fonts.may_ask(&fetching, 2), "it would be fetched twice");
    assert!(grid.preview_fonts.may_ask(&shown, 2), "a face the new fonts no longer hold must be asked for again");
}

/// Our own metadata-only SFNT fixture: one Windows-English family name and an empty
/// outline table. It is scanned by the catalog, never rendered or installed on the OS.
fn family_name_fixture(family: &str) -> Vec<u8> {
    let name: Vec<u8> = family.encode_utf16().flat_map(u16::to_be_bytes).collect();
    let name_len = u16::try_from(name.len()).unwrap();
    let mut font = vec![0, 1, 0, 0, 0, 2, 0, 32, 0, 1, 0, 0];
    for (tag, len) in [(b"glyf", 0_u32), (b"name", u32::from(name_len) + 18)] {
        font.extend(tag);
        font.extend(0_u32.to_be_bytes()); // No checksums are needed for metadata scanning.
        font.extend(44_u32.to_be_bytes());
        font.extend(len.to_be_bytes());
    }
    for value in [0_u16, 1, 18, 3, 1, 0x0409, 1, name_len, 0] {
        font.extend(value.to_be_bytes());
    }
    font.extend(name);
    font
}

#[test]
fn installed_aliases_keep_one_installed_library_row() {
    use craft_font_manager::craft_font_catalog::Os;
    use craft_font_manager::store::NoStore;
    let root = std::env::temp_dir().join(format!("font-grid-family-aliases-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    for (file, family) in [("nova.ttf", "NovaMono"), ("fell.ttf", "IM FELL English"), ("local.ttf", "Local Only Font")] {
        std::fs::write(root.join(file), family_name_fixture(family)).unwrap();
    }
    let catalog = Arc::new(
        Catalog::new(craft_font_manager::FontEnv { os: Os::None, font_store: Some(root.clone()), ..Default::default() }).with_font_service(false),
    );
    catalog.rescan();
    assert_eq!(catalog.family("Nova Mono").as_deref(), Some("NovaMono"), "fixture must exercise the catalog's alias resolver");
    assert_eq!(catalog.family("IM Fell English").as_deref(), Some("IM FELL English"));
    let index = Arc::new(craft_font_manager::index::bundled().unwrap());
    let names = ["Nova Mono", "IM Fell English", "IM Fell English SC", "Abel"];
    let families = load::families(&index).into_iter().filter(|f| names.contains(&f.family.as_str())).collect();
    let mut grid = FontGrid { initialized: true, index: Some(index), families, ..Default::default() };
    let store: Arc<dyn Installer> = Arc::new(NoStore);

    grid.refresh(&catalog, &store);

    for (label, internal) in [("Nova Mono", "NovaMono"), ("IM Fell English", "IM FELL English")] {
        let row = grid.families.iter().find(|f| f.family == label).unwrap();
        assert!(row.installed, "{label} was installed under {internal}, but still offers Install");
        assert!(!row.source_id.is_empty(), "the downloadable source must stay on the library row");
        assert_eq!(grid.families.iter().filter(|f| f.family == label || f.family == internal).count(), 1, "duplicate installed alias for {label}");
    }
    for label in ["IM Fell English SC", "Abel"] {
        assert!(!grid.families.iter().find(|f| f.family == label).unwrap().installed, "a different family was incorrectly marked installed");
    }
    assert!(grid.families.iter().any(|f| f.family == "Local Only Font" && f.installed), "an installed-only family disappeared");
    assert_eq!(grid.families.iter().filter(|f| f.installed).count(), 3);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_document_font_is_not_an_installed_library_family() {
    use craft_font_manager::craft_font_catalog::{Limits, Os, Source};
    use craft_font_manager::store::NoStore;
    let catalog = Arc::new(Catalog::new(craft_font_manager::FontEnv { os: Os::None, ..Default::default() }).with_font_service(false));
    catalog.add_bytes(epaint_default_fonts::UBUNTU_LIGHT.to_vec(), Source::Document, &Limits::default()).unwrap();
    assert!(catalog.family("Ubuntu").is_some(), "the document font must be resolvable");
    let index = Arc::new(craft_font_manager::index::bundled().unwrap());
    let families = load::families(&index).into_iter().filter(|f| f.family == "Ubuntu").collect();
    let mut grid = FontGrid { initialized: true, index: Some(index), families, ..Default::default() };
    let store: Arc<dyn Installer> = Arc::new(NoStore);

    grid.refresh(&catalog, &store);

    assert_eq!(grid.families.len(), 1);
    assert!(!grid.families[0].installed, "an embedded document font must not make the library offer it as installed");
}

#[test]
fn noninstalled_exact_name_does_not_shadow_installed_alias() {
    use craft_font_manager::craft_font_catalog::{Limits, Os, Source};
    use craft_font_manager::store::NoStore;
    let root = std::env::temp_dir().join(format!("font-grid-shadowed-alias-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("nova.ttf"), family_name_fixture("NovaMono")).unwrap();
    let catalog = Arc::new(
        Catalog::new(craft_font_manager::FontEnv { os: Os::None, font_store: Some(root.clone()), ..Default::default() }).with_font_service(false),
    );
    catalog.rescan();
    let index = Arc::new(craft_font_manager::index::bundled().unwrap());
    let families = load::families(&index).into_iter().filter(|f| f.family == "Nova Mono").collect();
    let mut grid = FontGrid { initialized: true, index: Some(index), families, ..Default::default() };
    let store: Arc<dyn Installer> = Arc::new(NoStore);
    for (source, name) in [(Source::App, "Nova Mono"), (Source::Document, "Nova Mono"), (Source::Document, "NovaMono")] {
        catalog.add_bytes(family_name_fixture(name), source, &Limits::default()).unwrap();
        assert_eq!(catalog.family("Nova Mono").as_deref(), Some(name));
        grid.refresh(&catalog, &store);
        assert!(grid.families.iter().any(|f| f.family == "Nova Mono" && f.installed), "noninstalled exact name shadows the installed alias");
        assert_eq!(grid.families.len(), 1, "duplicate installed alias");
        catalog.remove_added(source);
    }
    std::fs::remove_dir_all(root).unwrap();
}
