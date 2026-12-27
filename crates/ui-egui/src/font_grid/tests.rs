use super::*;
use craft_font_manager::index::Family;
use craft_font_manager::store::{Call, Downloaded, FakeStore, NoStore, Progress, RemoveRequest, StoreError};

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
    let store: Arc<dyn Installer> = Arc::new(NoStore);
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
        first = grid.typeface(ui, &catalog, &item, "");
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
            drawn = grid.typeface(ui, &catalog, &item, "");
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

#[test]
fn sample_subset_uses_codepoints_for_non_latin_text_and_ascii_otherwise() {
    assert_eq!(sample_subset("Make every pixel yours"), Subset::Ascii);
    assert_eq!(subset_tag(&sample_subset("Make every pixel yours")), "ascii");

    let arabic = sample_subset("مرحبا");
    match &arabic {
        Subset::Codepoints(codepoints) => {
            assert!(codepoints.contains('م'));
            assert!(codepoints.contains('ا'));
        }
        other => panic!("expected Subset::Codepoints for Arabic sample, got {other:?}"),
    }
    let arabic_tag = subset_tag(&arabic);
    assert!(arabic_tag.starts_with("u/"), "unexpected subset tag: {arabic_tag}");

    let cyrillic = sample_subset("Привет");
    assert_ne!(
        format!("library-preview/Abel#{}", subset_tag(&arabic)),
        format!("library-preview/Abel#{}", subset_tag(&cyrillic)),
        "different non-Latin samples must not collide on the same preview key"
    );
}

#[test]
fn a_subset_has_the_composed_letters_the_ellipsis_and_the_first_characters_of_a_long_sample() {
    let characters = |sample: &str| match sample_subset(sample) {
        Subset::Codepoints(codepoints) => codepoints,
        other => panic!("expected the characters of {sample:?}, got {other:?}"),
    };
    let decomposed = characters("vo\u{302}tre");
    assert!(['v', 'o', '\u{302}', 'ô', '…'].into_iter().all(|c| decomposed.contains(c)), "{decomposed:?}");

    let long: Vec<char> = ('\u{4e00}'..).take(MAX_CODEPOINTS * 2).collect();
    let subset = characters(&long.iter().collect::<String>());
    assert!(subset.contains('…') && subset.len() <= MAX_CODEPOINTS, "the service refuses {} characters", subset.len());
    let had = long.iter().take_while(|c| subset.contains(**c)).count();
    assert_eq!(had + 1, subset.len(), "the characters asked for are not the first ones");
    assert!(PreviewKey::new(&"a".repeat(64), Instance::List, Subset::Codepoints(subset)).is_some());
}

/// `font` as a WOFF2 file, as the preview service answers: its tables as they are, in a brotli
/// stream of stored blocks.
fn woff2(font: &[u8]) -> Vec<u8> {
    let word = |at: usize| u32::from_be_bytes(font[at..at + 4].try_into().unwrap());
    let count = usize::from(u16::from_be_bytes([font[4], font[5]]));
    let (mut directory, mut tables) = (Vec::new(), Vec::new());
    for record in (0..count).map(|i| 12 + 16 * i) {
        let tag = &font[record..record + 4];
        let (offset, length) = (word(record + 8) as usize, word(record + 12));
        // An arbitrary tag; the top bits say that glyf and loca are not transformed.
        directory.push(if matches!(tag, b"glyf" | b"loca") { 0xff } else { 0x3f });
        directory.extend_from_slice(tag);
        let groups = (0..5).rev().map(|i| (length >> (7 * i)) as u8 & 0x7f).skip_while(|group| *group == 0).collect::<Vec<_>>();
        directory.extend(groups.iter().enumerate().map(|(i, group)| if i + 1 < groups.len() { group | 0x80 } else { *group }));
        tables.extend_from_slice(&font[offset..offset + length as usize]);
    }
    let mut stream = Vec::new();
    for (i, block) in tables.chunks(1 << 16).enumerate() {
        // Not the last block, a 16-bit length, stored. The first also has the window size's bit.
        let header = ((block.len() as u32 - 1) << 3 | 1 << 19) << u32::from(i == 0);
        stream.extend_from_slice(&header.to_le_bytes()[..3]);
        stream.extend_from_slice(block);
    }
    stream.push(3);
    let mut out = b"wOF2".to_vec();
    out.extend_from_slice(&font[..4]);
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&[font[4], font[5], 0, 0]);
    out.extend_from_slice(&((12 + 16 * count + tables.len()) as u32).to_be_bytes());
    out.extend_from_slice(&(stream.len() as u32).to_be_bytes());
    out.resize(48, 0);
    out.extend_from_slice(&directory);
    out.extend_from_slice(&stream);
    out.resize(out.len().next_multiple_of(4), 0);
    let length = (out.len() as u32).to_be_bytes();
    out[8..12].copy_from_slice(&length);
    out
}

/// Printable ASCII, and nothing else.
const ASCII_FONT: &[u8] = include_bytes!("../../../../docs/preview-fonts/dmsans.ttf");

/// A stand-in for the preview service and the store's preview settings.
struct Service {
    /// The preview service that is set.
    url: std::sync::Mutex<Option<String>>,
    enabled: std::sync::atomic::AtomicBool,
    failing: std::sync::atomic::AtomicBool,
    /// While set, the service has no font for a new request.
    lacking: std::sync::atomic::AtomicBool,
    /// While set, requests wait, until they are cancelled.
    held: std::sync::atomic::AtomicBool,
    /// The font sent for a sample's own characters. ASCII is always [`ASCII_FONT`].
    font: &'static [u8],
    /// The service and the subset part of each URL asked for.
    asked: std::sync::Mutex<Vec<(String, String)>>,
}

impl craft_font_store::PreviewStore for Service {
    fn preview_service(&self) -> Option<String> {
        self.url.lock().unwrap().clone()
    }

    fn previews_enabled(&self) -> bool {
        self.enabled.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// The grid asks this store only about previews; the rest is a store with no folder.
impl Installer for Service {
    fn downloads_allowed(&self) -> bool {
        false
    }
    fn allow_downloads(&self, allow: bool) -> Result<(), StoreError> {
        NoStore.allow_downloads(allow)
    }
    fn install(&self, index: &Index, family: &Family, progress: &mut dyn FnMut(Progress)) -> Result<(), StoreError> {
        NoStore.install(index, family, progress)
    }
    fn install_file(&self, index: &Index, family: &Family, file: &str, progress: &mut dyn FnMut(Progress)) -> Result<(), StoreError> {
        NoStore.install_file(index, family, file, progress)
    }
    fn remove(&self, request: &RemoveRequest) -> Result<(), StoreError> {
        NoStore.remove(request)
    }
    fn download(&self, index: &Index, family: &Family, progress: &mut dyn FnMut(Progress)) -> Result<Vec<Downloaded>, StoreError> {
        NoStore.download(index, family, progress)
    }
}

const FIRST_SERVICE: &str = "https://fonts.example.com";
const OTHER_SERVICE: &str = "https://other.example.com";

/// [`Service`] as the pool's way to download.
struct Requests(Arc<Service>);

impl craft_font_store::preview::Fetch for Requests {
    fn get(&self, url: &str, _max: u64, cancel: &craft_font_store::Cancel) -> Result<Vec<u8>, craft_font_store::FetchError> {
        use std::sync::atomic::Ordering::SeqCst;
        let lacking = self.0.lacking.load(SeqCst);
        let (service, path) = url.split_once("/v1/").unwrap();
        let subset = path.split_once("/list/").unwrap().1.to_owned();
        self.0.asked.lock().unwrap().push((service.to_owned(), subset.clone()));
        while self.0.held.load(SeqCst) && !cancel.is_cancelled() {
            std::thread::yield_now();
        }
        if self.0.failing.load(SeqCst) {
            return Err(craft_font_store::FetchError::Failed("HTTP 429".into()));
        }
        if lacking {
            return Err(craft_font_store::FetchError::Failed("HTTP 404".into()));
        }
        Ok(woff2(if subset == "ascii.woff2" { ASCII_FONT } else { self.0.font }))
    }
}

/// The grid over a [`Service`], showing one family of the bundled index.
struct Page {
    ctx: egui::Context,
    grid: FontGrid,
    catalog: Arc<Catalog>,
    service: Arc<Service>,
    item: LibraryFamily,
    time: f64,
}

impl Page {
    fn new(font: &'static [u8]) -> Self {
        Self::with_catalog(font, "DM Sans", Arc::new(Catalog::new(craft_font_manager::FontEnv::default())))
    }

    fn with_catalog(font: &'static [u8], family: &str, catalog: Arc<Catalog>) -> Self {
        let service = Arc::new(Service {
            url: std::sync::Mutex::new(Some(FIRST_SERVICE.into())),
            enabled: true.into(),
            failing: false.into(),
            lacking: false.into(),
            held: false.into(),
            font,
            asked: std::sync::Mutex::default(),
        });
        let index = Arc::new(craft_font_manager::index::bundled().unwrap());
        let item = load::families(&index).into_iter().find(|item| item.family == family).unwrap();
        let pool = Previews::new(service.clone()).with_fetcher(Arc::new(Requests(service.clone()))).with_cache(None);
        let grid = FontGrid { index: Some(index), previews: Some(pool), ..FontGrid::default() };
        Self { ctx: egui::Context::default(), grid, catalog, service, item, time: 0.0 }
    }

    /// Draws the card with `sample`, `after` seconds later, and returns the font it is drawn in.
    fn draw(&mut self, sample: &str, after: f64) -> FontFamily {
        self.time += after;
        let store: Arc<dyn Installer> = self.service.clone();
        let mut family = FontFamily::Proportional;
        let input = egui::RawInput { time: Some(self.time), ..Default::default() };
        self.ctx
            .run_ui(input, |ui| {
                self.grid.drop_previews(ui.ctx());
                self.grid.poll_previews(ui, &store);
                family = self.grid.typeface(ui, &self.catalog, &self.item, sample);
                self.grid.cancel_unwanted();
            })
            .drop_without_applying_deltas();
        family
    }

    /// Draws `sample` until its own subset is what the card is drawn in.
    fn load(&mut self, sample: &str) -> FontFamily {
        let own = FontFamily::Name(format!("library-preview/{}#{}", self.item.family, subset_tag(&sample_subset(sample))).into());
        wait_until("the sample's subset never arrived", || self.draw(sample, 0.05) == own);
        own
    }

    /// Draws `sample` until no request is running and every result is taken in.
    fn settle(&mut self, sample: &str) {
        wait_until("a request never ended", || {
            self.draw(sample, 0.0);
            self.grid.pending_previews.is_empty()
        });
    }

    /// The subset part of each URL asked for.
    fn asked(&self) -> Vec<String> {
        self.service.asked.lock().unwrap().iter().map(|(_, subset)| subset.clone()).collect()
    }

    /// Waits until each request has its answer, without drawing, so the grid has not read it.
    fn answered(&self) {
        wait_until("a request was never answered", || self.grid.previews.as_ref().unwrap().pending() == 0);
    }

    /// The characters of `sample` that show nothing in `family`.
    fn blanks(&self, sample: &str, family: &FontFamily) -> String {
        let line = specimen::tests::drawn(&self.ctx, sample, family, 4000.0);
        line.into_iter().filter(|(c, _, shows)| !shows && !c.is_whitespace()).map(|(c, ..)| c).collect()
    }
}

#[test]
fn characters_a_preview_lacks_show_while_it_loads_once_it_is_here_and_when_the_ui_font_gets_them_later() {
    // The service has none of the Cyrillic: it answers with a font of ASCII only.
    let mut page = Page::new(ASCII_FONT);
    // At first the UI font has no Cyrillic either.
    let mut fonts = egui::FontDefinitions::empty();
    fonts.font_data.insert("ui".into(), Arc::new(egui::FontData::from_static(ASCII_FONT)));
    fonts.families.insert(FontFamily::Proportional, vec!["ui".into()]);
    fonts.families.insert(FontFamily::Monospace, vec!["ui".into()]);
    page.ctx.set_fonts(fonts);
    page.load("Hello");
    page.load("Hello Привет");

    let cyrillic = |page: &Page, family: &FontFamily| page.ctx.fonts_mut(|f| f.has_glyph(&egui::FontId::new(14.0, family.clone()), 'П'));
    assert!(!cyrillic(&page, &FontFamily::Proportional));
    page.ctx.add_font(egui::epaint::text::FontInsert::new(
        "system",
        egui::FontData::from_static(epaint_default_fonts::UBUNTU_LIGHT),
        vec![egui::epaint::text::InsertFontFamily { family: FontFamily::Proportional, priority: egui::epaint::text::FontPriority::Lowest }],
    ));
    let own = page.draw("Hello Привет", 0.0);
    assert!(cyrillic(&page, &FontFamily::Proportional) && !cyrillic(&page, &own), "the fixture does not tell the fonts apart");
    assert_eq!(page.blanks("Hello Привет", &own), "", "the subset is here and lacks the characters");

    let before = page.draw("Hello Привет, я", 0.0);
    assert_eq!(before, own, "the card left its font while the next subset loads");
    assert_eq!(page.blanks("Hello Привет, я", &before), "", "an older subset is drawn");
}

#[test]
fn a_preview_that_failed_is_asked_for_again_after_a_while() {
    let mut page = Page::new(epaint_default_fonts::UBUNTU_LIGHT);
    page.service.failing.store(true, std::sync::atomic::Ordering::SeqCst);
    page.draw("vôtre", 0.0);
    page.settle("vôtre");
    let failed = page.asked().len();
    assert_eq!(failed, 1);
    page.service.failing.store(false, std::sync::atomic::Ordering::SeqCst);
    page.draw("vôtre", 1.0);
    page.settle("vôtre");
    assert_eq!(page.asked().len(), failed, "a failed preview was asked for again at once");
    page.draw("vôtre", PREVIEW_RETRY);
    page.load("vôtre");
}

#[test]
fn a_preview_the_service_does_not_have_is_asked_for_again_after_a_longer_while() {
    let mut page = Page::new(epaint_default_fonts::UBUNTU_LIGHT);
    page.service.lacking.store(true, std::sync::atomic::Ordering::SeqCst);
    // Another sample in between does not end the wait.
    for sample in ["vôtre", "Hello", "vôtre"] {
        page.draw(sample, PREVIEW_RETRY * 2.0);
        page.settle(sample);
        page.draw(sample, PREVIEW_RETRY * 2.0);
        page.settle(sample);
    }
    assert_eq!(page.asked().len(), 2, "a preview the service does not have was asked for again: {:?}", page.asked());
    page.service.lacking.store(false, std::sync::atomic::Ordering::SeqCst);
    page.draw("vôtre", PREVIEW_MISSING_RETRY);
    page.load("vôtre");
}

#[test]
fn a_new_service_is_asked_at_once_for_what_the_old_one_did_not_have() {
    use std::sync::atomic::Ordering::SeqCst;
    // When the service changes, the old one's 404 is still to come, is here but not read, or is read.
    for old in ["to come", "here", "read"] {
        for changes in [&[Some(OTHER_SERVICE)][..], &[None, Some(OTHER_SERVICE)], &[None, Some(FIRST_SERVICE)]] {
            let case = format!("the 404 is {old}, the service changes to {changes:?}");
            let mut page = Page::new(epaint_default_fonts::UBUNTU_LIGHT);
            page.service.lacking.store(true, SeqCst);
            page.service.held.store(old == "to come", SeqCst);
            page.draw("vôtre", 0.0);
            wait_until("the request never started", || !page.asked().is_empty());
            match old {
                "here" => page.answered(),
                "read" => page.settle("vôtre"),
                _ => {}
            }
            page.service.lacking.store(false, SeqCst);
            for service in changes {
                *page.service.url.lock().unwrap() = service.map(str::to_owned);
                // The next look at the store's settings.
                page.draw("vôtre", 3.0);
            }
            page.service.held.store(false, SeqCst);
            page.settle("vôtre");
            let services: Vec<String> = page.service.asked.lock().unwrap().iter().map(|(service, _)| service.clone()).collect();
            assert_eq!(services, [FIRST_SERVICE, changes.last().unwrap().unwrap()], "{case}");
            page.load("vôtre");
        }
    }
}

#[test]
fn a_font_that_fits_only_in_place_of_its_cards_last_one_takes_its_bytes() {
    let new = epaint_default_fonts::UBUNTU_LIGHT;
    let mut page = Page::new(new);
    let old = page.load("Hello");
    // Two more cards on screen leave too little room for the new font, even in place of the old one.
    // Without the small one there is just enough.
    let (small, large) = ("library-preview/small", "library-preview/large");
    let slack = ASCII_FONT.len() / 2;
    page.grid.preview_fonts.hold(small, slack * 2, 0);
    page.grid.preview_fonts.hold(large, preview_fonts::BUDGET - new.len() - slack, 0);
    let draw = |page: &mut Page, sample: &str, others: &[&str]| {
        for other in others {
            page.grid.preview_fonts.drawn(other, page.ctx.cumulative_pass_nr(), true);
        }
        page.draw(sample, TYPING_PAUSE)
    };
    for _ in 0..3 {
        assert_eq!(draw(&mut page, "vôtre", &[small, large]), old);
    }
    page.answered();
    for _ in 0..10 {
        assert_eq!(draw(&mut page, "vôtre", &[small, large]), old, "the card lost its font to one that does not fit");
    }
    page.answered();
    assert_eq!(page.asked().len(), 2, "a font that does not fit is loaded again and again");

    // The small one scrolls away.
    let own = |sample: &str| FontFamily::Name(format!("library-preview/DM Sans#{}", subset_tag(&sample_subset(sample))).into());
    for _ in 0..10 {
        let drawn = draw(&mut page, "vôtre", &[large]);
        assert!(drawn == old || drawn == own("vôtre"), "the card was drawn in {drawn:?} in between");
        page.answered();
    }
    assert_eq!(draw(&mut page, "vôtre", &[large]), own("vôtre"), "the font never took the place of the last one");

    // The sample changes on the pass that takes in the font for the last one, or goes back.
    for (typed, then) in [("vôtre é", "vôtre éà"), ("vôtre à", "vôtre éà")] {
        // Typed, then asked for: the answer is not read before the sample changes.
        for _ in 0..2 {
            draw(&mut page, typed, &[large]);
        }
        page.answered();
        for _ in 0..10 {
            assert_ne!(draw(&mut page, then, &[large]), FontFamily::Proportional, "{typed}, then {then}: the card lost its font");
            page.answered();
        }
        assert_eq!(draw(&mut page, then, &[large]), own(then));
    }
}

#[test]
fn typing_asks_once_it_pauses_and_drops_what_the_sample_no_longer_needs() {
    let mut page = Page::new(epaint_default_fonts::UBUNTU_LIGHT);
    page.load("v");
    for typed in ["vô", "vôt", "vôtr", "vôtre"] {
        page.draw(typed, TYPING_PAUSE / 2.0);
    }
    assert_eq!(page.asked(), ["ascii.woff2"], "a request was sent while typing");
    page.load("vôtre");
    let subset = |sample: &str| format!("{}.woff2", subset_tag(&sample_subset(sample)));
    assert_eq!(page.asked(), ["ascii.woff2".to_owned(), subset("vôtre")]);

    // A request that is still running when the sample moves on delivers nothing.
    page.service.held.store(true, std::sync::atomic::Ordering::SeqCst);
    page.draw("vôtre é", 0.0);
    page.draw("vôtre é", TYPING_PAUSE * 2.0);
    wait_until("the request never started", || page.asked().contains(&subset("vôtre é")));
    page.draw("vôtre éà", 0.0);
    assert_eq!(page.grid.previews.as_ref().unwrap().pending(), 0, "a request for characters no longer shown keeps running");
    page.service.held.store(false, std::sync::atomic::Ordering::SeqCst);
    page.load("vôtre éà");
    let stale = FontFamily::Name(format!("library-preview/DM Sans#{}", subset_tag(&sample_subset("vôtre é"))).into());
    assert!(!page.ctx.fonts(|f| f.definitions().families.contains_key(&stale)), "a font for characters no longer shown was registered");
}

#[test]
fn a_card_keeps_its_font_until_the_next_one_is_here() {
    let mut page = Page::new(epaint_default_fonts::UBUNTU_LIGHT);
    let ascii = page.load("v");
    let mut drawn = Vec::new();
    for typed in ["vô", "vôt", "vôtre"] {
        drawn.push(page.draw(typed, 0.1));
    }
    assert!(drawn.iter().all(|family| *family == ascii), "the card changed fonts while typing: {drawn:?}");
    let own = page.load("vôtre");
    // Turned off while a sample it has no subset for is shown, the card still has a font to draw.
    page.service.enabled.store(false, std::sync::atomic::Ordering::SeqCst);
    page.draw("vôtre é", 0.0);
    page.draw("vôtre é", TYPING_PAUSE * 2.0);
    page.settle("vôtre é");
    let asked = page.asked().len();
    assert_eq!(page.draw("vôtre é", 5.0), own);
    // Back on, the subset is asked for at once, not held back as a failed one.
    page.service.enabled.store(true, std::sync::atomic::Ordering::SeqCst);
    page.draw("vôtre é", 5.0);
    page.settle("vôtre é");
    assert_eq!(page.asked().len(), asked + 1);
    page.load("vôtre é");
}

#[test]
fn an_installed_font_replaces_its_preview_unless_its_file_is_too_large() {
    let small = epaint_default_fonts::UBUNTU_LIGHT;
    let mut large = small.to_vec();
    large.resize(load::MAX_INSTALLED_PREVIEW_BYTES + 1, 0);
    for (name, file, replaced) in [("small", small, true), ("large", large.as_slice(), false)] {
        let root = std::env::temp_dir().join(format!("font-grid-replaced-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let folder = root.join("usr/share/fonts");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("Ubuntu-Light.ttf"), file).unwrap();
        let env = craft_font_manager::FontEnv { os: craft_font_manager::craft_font_catalog::Os::Unix, root: root.clone(), ..Default::default() };
        let catalog = Arc::new(Catalog::new(env).with_font_service(false));
        catalog.rescan();
        assert!(catalog.family("Ubuntu").is_some(), "the fixture's font is not the index's family");

        let mut page = Page::with_catalog(epaint_default_fonts::UBUNTU_LIGHT, "Ubuntu", catalog);
        let preview = page.load("vôtre");
        page.item.installed = true;
        assert_eq!(page.draw("vôtre", 0.0), preview, "the card lost its font while the installed one loads");
        wait_until("the installed file was never read", || {
            page.draw("vôtre", 0.0);
            page.grid.pending_installed.is_empty()
        });
        let whole = FontFamily::Name("library-preview/Ubuntu".into());
        page.draw("vôtre", 0.0);
        assert_eq!(page.draw("vôtre", 0.0), if replaced { whole } else { preview }, "{name}");
        if !replaced {
            page.load("vôtre é");
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
