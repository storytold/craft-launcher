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

/// Where the single font `font` records the offset and then the length of its table `tag`.
fn table_record(font: &[u8], tag: &[u8; 4]) -> usize {
    let tables = usize::from(u16::from_be_bytes([font[4], font[5]]));
    (0..tables).map(|i| 12 + 16 * i).find(|at| font[*at..].starts_with(tag)).unwrap() + 8
}

/// Where table `tag` lies in the single font `font`.
fn table(font: &[u8], tag: &[u8; 4]) -> std::ops::Range<usize> {
    let be32 = |at: usize| u32::from_be_bytes(font[at..at + 4].try_into().unwrap()) as usize;
    let record = table_record(font, tag);
    be32(record)..be32(record) + be32(record + 4)
}

/// The weight `font` states in its OS/2 table.
fn weight(font: &[u8]) -> u16 {
    let at = table(font, b"OS/2").start + 4;
    u16::from_be_bytes([font[at], font[at + 1]])
}

/// Ubuntu Light under the names and weight of a regular style of the same family.
fn ubuntu_roman() -> Vec<u8> {
    let mut font = epaint_default_fonts::UBUNTU_LIGHT.to_vec();
    let utf16 = |text: &str| text.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>();
    let (light, roman) = (utf16("Light"), utf16("Roman"));
    let names = table(&font, b"name");
    while let Some(at) = font[names.clone()].windows(light.len()).position(|bytes| bytes == light) {
        font[names.start + at..][..roman.len()].copy_from_slice(&roman);
    }
    let at = table(&font, b"OS/2").start + 4;
    font[at..at + 2].copy_from_slice(&400u16.to_be_bytes());
    font
}

/// `fonts` in one collection file, padded to more than `over` bytes.
fn collection(fonts: &[Vec<u8>], over: u64) -> Vec<u8> {
    let mut starts = b"ttcf\x00\x01\x00\x00".to_vec();
    starts.extend((fonts.len() as u32).to_be_bytes());
    let mut start = starts.len() + 4 * fonts.len();
    let mut faces = Vec::new();
    for font in fonts {
        starts.extend((start as u32).to_be_bytes());
        let mut font = font.clone();
        // A collection's tables are placed from the start of the file, not of their font.
        for record in 0..usize::from(u16::from_be_bytes([font[4], font[5]])) {
            let at = 12 + 16 * record + 8;
            let offset = u32::from_be_bytes(font[at..at + 4].try_into().unwrap()) + start as u32;
            font[at..at + 4].copy_from_slice(&offset.to_be_bytes());
        }
        start += font.len();
        faces.extend(font);
    }
    let mut file = [starts, faces].concat();
    file.resize(file.len().max(over as usize + 1), 0);
    file
}

/// The font the page registers to preview the installed `family`, with `files` as the installed
/// fonts, in a folder named for `name`.
fn installed_preview_of(name: &str, family: &str, files: &[Vec<u8>]) -> Option<Arc<egui::FontData>> {
    preview_after(name, family, files, |_| {})
}

/// [`installed_preview_of`] when `change` was made to the files after the scan that found them.
fn preview_after(name: &str, family: &str, files: &[Vec<u8>], change: impl FnOnce(&[std::path::PathBuf])) -> Option<Arc<egui::FontData>> {
    let dir = std::env::temp_dir().join(format!("font-grid-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let paths: Vec<_> = (0..files.len()).map(|i| dir.join(format!("{i}.ttf"))).collect();
    for (path, bytes) in paths.iter().zip(files) {
        std::fs::write(path, bytes).unwrap();
    }
    let catalog = Arc::new(Catalog::of_files(paths.clone()));
    catalog.rescan();
    assert!(catalog.styles(family).len() > 1, "{family} is not installed in more than one style");
    change(&paths);
    let item = LibraryFamily {
        family: family.to_owned(),
        source_id: String::new(),
        script: String::new(),
        category: String::new(),
        styles_count: files.len(),
        variable: false,
        source: String::new(),
        installed: true,
        favourite: false,
    };
    let mut grid = FontGrid::default();
    let ctx = egui::Context::default();
    // The first pass asks for the font, and the second has it.
    for _ in 0..2 {
        let draw = |ui: &mut Ui| {
            grid.typeface(ui, &catalog, &item);
        };
        ctx.run_ui(egui::RawInput::default(), draw).drop_without_applying_deltas();
    }
    let _ = std::fs::remove_dir_all(&dir);
    ctx.fonts(|fonts| fonts.definitions().font_data.get(&format!("library-preview/{family}")).cloned())
}

#[test]
fn an_installed_family_is_previewed_in_its_regular_not_its_lightest_style() {
    let light = epaint_default_fonts::UBUNTU_LIGHT.to_vec();
    assert!(weight(&light) < 400);
    let preview = installed_preview_of("regular", "Ubuntu", &[light, ubuntu_roman()]).unwrap();
    assert_eq!(weight((*preview.font).as_ref()), 400);
}

/// Figtree's file is Light until its weight is set: Regular is one of its named settings.
#[test]
fn an_installed_variable_font_is_previewed_at_its_regular_setting() {
    let figtree = include_bytes!("../../../../assets/fonts/Figtree-Variable.ttf").to_vec();
    assert!(weight(&figtree) < 400);
    let preview = installed_preview_of("variable", "Figtree", &[figtree]).unwrap();
    assert_eq!(preview.tweak.coords, egui::epaint::text::VariationCoords::new([(b"wght", 400.0)]));
}

/// The size limit is on what stays in memory, which is one face and not the file it came from.
#[test]
fn a_face_of_a_collection_over_the_size_limit_is_previewed() {
    let faces = [epaint_default_fonts::UBUNTU_LIGHT.to_vec(), ubuntu_roman()];
    let preview = installed_preview_of("collection", "Ubuntu", &[collection(&faces, MAX_INSTALLED_PREVIEW)]);
    let preview = preview.expect("the family is drawn in the interface font");
    assert_eq!(weight((*preview.font).as_ref()), 400);
}

#[test]
fn a_family_whose_regular_is_over_the_size_limit_is_previewed_in_another_style() {
    let mut regular = ubuntu_roman();
    // A table that the scan of installed fonts doesn't read, again at the end of the file and longer than the limit.
    let (record, rows, start) = (table_record(&regular, b"gasp"), table(&regular, b"gasp"), regular.len());
    let length = MAX_INSTALLED_PREVIEW as u32 + 1;
    regular.extend_from_within(rows);
    regular.resize(start + length as usize, 0);
    regular[record..record + 4].copy_from_slice(&(start as u32).to_be_bytes());
    regular[record + 4..record + 8].copy_from_slice(&length.to_be_bytes());
    let light = epaint_default_fonts::UBUNTU_LIGHT.to_vec();
    let preview = installed_preview_of("over-the-limit", "Ubuntu", &[light, regular]).expect("the family is drawn in the interface font");
    assert!(weight((*preview.font).as_ref()) < 400);
}

/// egui panics on a font that it can't parse, which would end the launcher.
#[test]
fn a_family_whose_regular_was_damaged_since_the_scan_is_previewed_in_another_style() {
    let light = epaint_default_fonts::UBUNTU_LIGHT.to_vec();
    let damage = |paths: &[std::path::PathBuf]| std::fs::write(&paths[1], [0; 4096]).unwrap();
    let preview = preview_after("damaged", "Ubuntu", &[light, ubuntu_roman()], damage).expect("the family is drawn in the interface font");
    assert!(weight((*preview.font).as_ref()) < 400);
}
