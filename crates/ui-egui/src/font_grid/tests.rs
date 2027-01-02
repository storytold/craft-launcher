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

    let ctx = egui::Context::default();
    grid.refresh(&ctx, &catalog, &store);
    assert!(grid.installed_generation.is_none(), "the page waited for the first scan");

    // Nothing but that refresh started a scan, so the catalog gets ready only if it did.
    wait_until("the refresh did not start the scan, or the scan never ended", || catalog.is_ready());
    assert!(!grid.warm(), "a scan that ended since the last refresh is not taken in yet: the page still has it to mark");
    grid.refresh(&ctx, &catalog, &store);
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

    let ctx = egui::Context::default();
    grid.refresh(&ctx, &catalog, &store);
    assert!(grid.index.is_none() && grid.index_job.is_some(), "the page did not wait for the running read");
    assert!(!grid.warm());

    catalog.scan_in_background();
    wait_until("the scan of the installed fonts never ended", || catalog.is_ready());
    grid.refresh(&ctx, &catalog, &store);
    assert!(grid.installed_generation.is_none() && !grid.warm(), "the page took the installed fonts in before the indexes");

    read.send(Ok(craft_font_manager::index::bundled().unwrap())).unwrap();
    wait_until("the page never took in the indexes", || {
        grid.warm_up(&ctx, &catalog, &store);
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
    let mut pass = || {
        let draw = |ui: &mut Ui| {
            grid.poll_installed_previews(ui);
            grid.typeface(ui, &catalog, &item);
        };
        ctx.run_ui(egui::RawInput::default(), draw).drop_without_applying_deltas();
        grid.pending_installed.is_empty()
    };
    // The first pass asks for the font, a later one takes it in, and the one after that has it.
    wait_until("the preview never finished loading on the worker thread", &mut pass);
    pass();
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
    let preview = installed_preview_of("collection", "Ubuntu", &[collection(&faces, load::MAX_INSTALLED_PREVIEW_BYTES)]);
    let preview = preview.expect("the family is drawn in the interface font");
    assert_eq!(weight((*preview.font).as_ref()), 400);
}

#[test]
fn a_family_whose_regular_is_over_the_size_limit_is_previewed_in_another_style() {
    let mut regular = ubuntu_roman();
    // A table that the scan of installed fonts doesn't read, again at the end of the file and longer than the limit.
    let (record, rows, start) = (table_record(&regular, b"gasp"), table(&regular, b"gasp"), regular.len());
    let length = load::MAX_INSTALLED_PREVIEW_BYTES as u32 + 1;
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

fn fresh_shown(grid: &FontGrid, settings: &FontSettings) -> Vec<usize> {
    let needle = grid.query.trim().to_lowercase();
    let mut shown: Vec<usize> = grid
        .families
        .iter()
        .enumerate()
        .filter(|(_, item)| {
            (grid.section != Section::Installed || item.installed)
                && (grid.section != Section::Favourites || settings.favourites.contains(&item.family))
                && (grid.category.is_empty() || item.category == grid.category)
                && (grid.source.is_empty() || grid.source == item.source)
                && grid.locale_matches(item)
                && (!grid.variable_only || item.variable)
                && (needle.is_empty() || item.family.to_lowercase().contains(&needle))
        })
        .map(|(i, _)| i)
        .collect();
    match grid.sort {
        FontOrder::Catalog => {}
        FontOrder::Name => shown.sort_by_cached_key(|i| grid.families[*i].family.to_lowercase()),
        FontOrder::Styles => shown.sort_by_key(|i| std::cmp::Reverse(grid.families[*i].styles_count)),
    }
    shown
}

fn assert_facets_and_shown(grid: &mut FontGrid, settings: &FontSettings, expect_recompute: bool) {
    let expected_categories: Vec<String> =
        grid.families.iter().map(|f| f.category.as_str()).filter(|s| !s.is_empty()).collect::<BTreeSet<_>>().into_iter().map(str::to_owned).collect();
    let expected_sources: Vec<(String, String)> =
        grid.families.iter().map(|f| f.source.as_str()).collect::<BTreeSet<_>>().into_iter().map(|s| (s.to_owned(), s.to_owned())).collect();
    let expected_scripts: Vec<(String, String)> = grid
        .index
        .iter()
        .flat_map(|idx| idx.scripts())
        .map(|script| (script.id.as_str(), script.name.as_str()))
        .chain(grid.families.iter().filter(|f| !f.script.is_empty()).map(|f| (f.script.as_str(), f.script.as_str())))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|(id, name)| (id.to_owned(), name.to_owned()))
        .collect();
    let expected_installed = grid.families.iter().filter(|f| f.installed).count();

    assert_eq!(grid.facets.categories, expected_categories);
    assert_eq!(grid.facets.sources, expected_sources);
    assert_eq!(grid.facets.scripts, expected_scripts);
    assert_eq!(grid.facets.installed_count, expected_installed);

    let recomputed = grid.ensure_shown(settings);
    assert_eq!(recomputed, expect_recompute);
    let expected_shown = fresh_shown(grid, settings);
    assert_eq!(grid.shown.as_ref(), expected_shown.as_slice());

    let cached = Arc::clone(&grid.shown);
    assert!(!grid.ensure_shown(settings), "unchanged inputs should hit the cache");
    assert!(Arc::ptr_eq(&grid.shown, &cached), "cache hit should reuse the shown allocation");
}

#[test]
fn cached_shown_and_facets_match_fresh_computation_and_skip_unchanged_recomputes() {
    let family = |name: &str, category: &str, source: &str, script: &str, styles: usize, variable: bool, installed: bool| LibraryFamily {
        family: name.to_owned(),
        source_id: String::new(),
        category: category.to_owned(),
        styles_count: styles,
        variable,
        source: source.to_owned(),
        script: script.to_owned(),
        installed,
        favourite: false,
    };

    let mut grid = FontGrid::default();
    let mut settings = FontSettings::default();
    grid.fixture(vec![
        family("Zeta Sans", "sans serif", "Google Fonts", "Latin", 2, false, true),
        family("alpha Serif", "serif", "Noto", "Cyrillic", 8, true, false),
        family("Beta Mono", "monospace", "Local", "Latin", 4, true, true),
        family("Gamma", "", "Google Fonts", "", 1, false, false),
    ]);
    assert_facets_and_shown(&mut grid, &settings, true);

    // Non-filter UI changes (preview size, sample text, favourites while outside Favourites tab)
    // must not invalidate the cached filtered/sorted order.
    settings.size = 64;
    settings.sample = "Quick test".into();
    settings.favourites.insert("Beta Mono".into());
    assert_facets_and_shown(&mut grid, &settings, false);

    grid.section = Section::Installed;
    assert_facets_and_shown(&mut grid, &settings, true);

    grid.section = Section::Favourites;
    assert_facets_and_shown(&mut grid, &settings, true);
    settings.favourites.insert("Zeta Sans".into());
    assert_facets_and_shown(&mut grid, &settings, true);

    grid.section = Section::All;
    assert_facets_and_shown(&mut grid, &settings, true);

    grid.category = "serif".into();
    assert_facets_and_shown(&mut grid, &settings, true);
    grid.category.clear();
    assert_facets_and_shown(&mut grid, &settings, true);

    grid.source = "Google Fonts".into();
    assert_facets_and_shown(&mut grid, &settings, true);
    grid.source.clear();
    assert_facets_and_shown(&mut grid, &settings, true);

    grid.script = "Latin".into();
    assert_facets_and_shown(&mut grid, &settings, true);
    grid.script.clear();
    assert_facets_and_shown(&mut grid, &settings, true);

    grid.variable_only = true;
    assert_facets_and_shown(&mut grid, &settings, true);
    grid.variable_only = false;
    assert_facets_and_shown(&mut grid, &settings, true);

    grid.query = "  ALPHA ".into();
    assert_facets_and_shown(&mut grid, &settings, true);
    grid.query.clear();
    assert_facets_and_shown(&mut grid, &settings, true);

    grid.sort = FontOrder::Name;
    assert_facets_and_shown(&mut grid, &settings, true);
    grid.sort = FontOrder::Styles;
    assert_facets_and_shown(&mut grid, &settings, true);
    grid.sort = FontOrder::Catalog;
    assert_facets_and_shown(&mut grid, &settings, true);

    // Updating families refreshes cached facets and invalidates shown.
    grid.fixture(vec![family("Delta Display", "display", "Custom", "Greek", 3, false, false)]);
    assert_facets_and_shown(&mut grid, &settings, true);

    // Indexed families also keep scripts/languages filtering in sync.
    let index = craft_font_manager::index::bundled().unwrap();
    let lang_id = index.languages().first().map(|l| l.id.clone()).unwrap_or_default();
    let (tx, rx) = mpsc::channel();
    tx.send(Ok(index)).unwrap();
    let mut indexed_grid = FontGrid { initialized: true, index_job: Some(rx), ..FontGrid::default() };
    let store: Arc<dyn Installer> = Arc::new(craft_font_manager::store::NoStore);
    indexed_grid.take_index(&store);
    assert_facets_and_shown(&mut indexed_grid, &settings, true);
    if !lang_id.is_empty() {
        indexed_grid.language = lang_id;
        assert_facets_and_shown(&mut indexed_grid, &settings, true);
    }
}

#[test]
fn installed_preview_loads_off_ui_thread_and_survives_font_replacement() {
    let root = std::env::temp_dir().join(format!("font-grid-installed-preview-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let fonts_dir = root.join("usr/share/fonts");
    std::fs::create_dir_all(&fonts_dir).unwrap();
    std::fs::write(fonts_dir.join("Ubuntu-Light.ttf"), epaint_default_fonts::UBUNTU_LIGHT).unwrap();
    let env = craft_font_manager::FontEnv { os: craft_font_manager::craft_font_catalog::Os::Unix, root: root.clone(), ..Default::default() };
    let catalog = Arc::new(Catalog::new(env).with_font_service(false));
    catalog.rescan();
    let family_name = catalog.faces().first().expect("scanned test font").family.clone();
    let item = LibraryFamily {
        family: family_name.clone(),
        source_id: String::new(),
        category: String::new(),
        styles_count: 1,
        variable: false,
        source: "Installed".into(),
        script: String::new(),
        installed: true,
        favourite: false,
    };

    let ctx = egui::Context::default();
    let mut grid = FontGrid::default();
    let mut first = FontFamily::Proportional;
    ctx.run_ui(egui::RawInput::default(), |ui| {
        first = grid.typeface(ui, &catalog, &item);
    })
    .drop_without_applying_deltas();
    assert_eq!(first, FontFamily::Proportional, "first pass should not block on disk I/O");

    let key = format!("library-preview/{family_name}");
    assert!(grid.pending_installed.contains(&key), "installed preview should be queued on the worker thread");
    grid.fonts_replaced();
    assert!(!grid.preview_fonts.may_ask(&key, ctx.cumulative_pass_nr() + 1), "in-flight installed preview should not be asked twice");

    let expected = FontFamily::Name(key.into());
    wait_until("installed preview never finished loading on the worker thread", || {
        let mut drawn = FontFamily::Proportional;
        ctx.run_ui(egui::RawInput::default(), |ui| {
            grid.poll_installed_previews(ui);
            drawn = grid.typeface(ui, &catalog, &item);
        })
        .drop_without_applying_deltas();
        drawn == expected
    });

    assert!(load::load_installed_preview(&catalog, "No Such Font Family").is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn retired_preview_loader_releases_unfinished_requests() {
    let mut grid = FontGrid { installed_loader: Some(load::InstalledLoader::start(egui::Context::default()).unwrap()), ..Default::default() };
    let key = "library-preview/pending";
    grid.preview_fonts.ask(key);
    grid.pending_installed.insert(key.into());
    assert!(!grid.preview_fonts.may_ask(key, 1));
    grid.retire_installed_loader();
    assert!(grid.installed_loader.is_none());
    assert!(grid.preview_fonts.may_ask(key, 2));
}

#[test]
fn a_settings_read_keeps_an_unchanged_grid_warm_and_adopts_changed_sources() {
    let index = Arc::new(craft_font_manager::index::bundled().unwrap());
    let mut grid = FontGrid { initialized: true, ..Default::default() };
    grid.set_index(Arc::clone(&index));
    grid.installed_generation = Some(1);
    let settings = FontSettings::default();
    grid.ensure_shown(&settings);
    assert!(!grid.shown.is_empty());
    grid.reconcile_index(&index);
    assert!(grid.warm());
    assert!(!grid.ensure_shown(&settings));
    grid.reconcile_index(&Arc::new(Index::default()));
    grid.ensure_shown(&settings);
    assert!(grid.shown.is_empty());
}

#[test]
fn waiting_for_font_indexes_does_not_schedule_polling_repaints() {
    use craft_font_manager::store::NoStore;
    let root = std::env::temp_dir().join(format!("font-grid-no-poll-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let env = craft_font_manager::FontEnv { os: craft_font_manager::craft_font_catalog::Os::Unix, root: root.clone(), ..Default::default() };
    let catalog = Arc::new(Catalog::new(env));
    catalog.scan_in_background();
    wait_until("the catalog scan never ended", || catalog.is_ready());
    let store: Arc<dyn Installer> = Arc::new(NoStore);
    let (_tx, job) = mpsc::channel();
    let mut grid = FontGrid { initialized: true, index_job: Some(job), ..FontGrid::default() };
    let mut settings = FontSettings::default();
    let ctx = egui::Context::default();
    let mut frame = || {
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 200.0))), ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| grid.toolbar(ui, &catalog, &store, &mut settings));
        output.textures_delta.clear();
        output.viewport_output.get(&egui::ViewportId::ROOT).map_or(std::time::Duration::MAX, |v| v.repaint_delay)
    };
    // Let initial egui layout/animation settle, then verify no 100 ms polling timer is armed.
    for _ in 0..3 {
        frame();
    }
    let delay = frame();
    assert!(delay > std::time::Duration::from_secs(1), "waiting on font index read polled for repaints: {delay:?}");
    let _ = std::fs::remove_dir_all(&root);
}
