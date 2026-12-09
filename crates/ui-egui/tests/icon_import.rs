//! The icon pack import window with an imported pack present, in its own test binary: the pack
//! registry is process-wide, so it can't share one with tests that count the packs.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use artcraft_launcher_core::icons::{self, ImportedPack};
use artcraft_launcher_core::protocol::{Backend, Capabilities, Command, Event};
use artcraft_launcher_core::status::InstallSource;
use artcraft_launcher_core::{Arch, Installed, Os, Platform, version};
use artcraft_launcher_ui_egui::{Host, LauncherUi, Settings};
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

struct Fake {
    sent: Rc<RefCell<Vec<Command>>>,
    /// What the backend tells the window on the next frame.
    events: Rc<RefCell<Vec<Event>>>,
}

impl Backend for Fake {
    fn send(&mut self, command: Command) {
        self.sent.borrow_mut().push(command);
    }
    fn poll(&mut self) -> Vec<Event> {
        std::mem::take(&mut *self.events.borrow_mut())
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities { manage_apps: true, reveal_label: "Show in Finder", self_update: true, desktop_shortcuts: false, import_icon_packs: true }
    }
    fn platform(&self) -> Option<Platform> {
        Some(Platform { os: Os::MacOs, arch: Arch::Arm64 })
    }
    fn now(&self) -> i64 {
        1_791_500_000
    }
}

/// The file the file browser hands out when it opens next; `None` is a browser the user cancels.
static NEXT_PICK: Mutex<Option<String>> = Mutex::new(None);

fn next_pick() -> MutexGuard<'static, Option<String>> {
    NEXT_PICK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A shell whose file browser hands out [`NEXT_PICK`].
struct Shell;
impl Host for Shell {
    fn pick_file(&mut self, _initial: Option<&str>, _kind: &str, _extensions: &[&str]) -> Option<String> {
        next_pick().take()
    }
}

/// The accessible name of `app`'s tile, the button that opens the file browser.
fn tile(app: &str) -> String {
    format!("{app}: choose a PNG file")
}

/// Runs frames until `app`'s tile stops moving: a scroll or a growing footer moves it over
/// several frames, and a click on a stale position hits another tile.
fn settle(h: &mut H, app: &str) {
    let mut last = h.get_by_role_and_label(Role::Button, &tile(app)).rect();
    for _ in 0..30 {
        h.run_steps(1);
        let now = h.get_by_role_and_label(Role::Button, &tile(app)).rect();
        if now == last {
            return;
        }
        last = now;
    }
}

/// Clicks `app`'s tile and picks `path` in the file browser it opens.
fn choose(h: &mut H, app: &str, path: &str) {
    *next_pick() = Some(path.to_string());
    h.get_by_role_and_label(Role::Button, &tile(app)).scroll_to_me();
    settle(h, app);
    h.get_by_role_and_label(Role::Button, &tile(app)).click();
    h.run_steps(3);
    assert!(next_pick().is_none(), "a click on the {app} tile opened the file browser");
}

/// The pack registry and the UI language are process-wide: tests of this binary take turns.
fn serial() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

type H = Harness<'static, Option<LauncherUi>>;
type Sent = Rc<RefCell<Vec<Command>>>;
type Told = Rc<RefCell<Vec<Event>>>;

fn harness() -> (H, Sent) {
    let (h, sent, _) = harness_with(Settings { notify: false, ..Default::default() });
    (h, sent)
}

/// Settings open on the Icon packs panel, the import window not open.
fn harness_with(settings: Settings) -> (H, Sent, Told) {
    let (mut h, sent, told) = harness_in_settings(settings);
    open_import(&mut h);
    (h, sent, told)
}

fn harness_in_settings(settings: Settings) -> (H, Sent, Told) {
    artcraft_launcher_ui_egui::i18n::set_test_lang(artcraft_launcher_ui_egui::i18n::Lang::EN);
    icons::set_imported(vec![ImportedPack {
        id: "imported/neon".into(),
        label: "Neon".into(),
        art: vec![("photocraft".into(), Arc::from(&[][..]))],
    }]);
    let sent = Rc::new(RefCell::new(Vec::new()));
    let told: Told = Rc::new(RefCell::new(Vec::new()));
    let mut backend = Some(Fake { sent: sent.clone(), events: told.clone() });
    let mut settings = Some(settings);
    let mut h = egui_kittest::HarnessBuilder::default()
        .with_accessibility_check(true)
        .with_render_cursor(false)
        .with_context_setup(|ctx| {
            artcraft_launcher_ui_egui::framework::install_headless(ctx);
            artcraft_launcher_ui_egui::theme::install_fonts(ctx, None);
            egui_extras::install_image_loaders(ctx);
            artcraft_launcher_ui_egui::theme::apply(ctx, artcraft_launcher_ui_egui::theme::ThemeChoice::Dark);
        })
        .with_size(egui::vec2(1180.0, 1200.0))
        .build_ui_state(
            move |ui, state: &mut Option<LauncherUi>| {
                if let (Some(backend), Some(settings)) = (backend.take(), settings.take()) {
                    *state = Some(LauncherUi::new(ui.ctx(), Box::new(backend), settings));
                }
                if let Some(launcher) = state {
                    launcher.logic(ui.ctx(), &mut Shell);
                    launcher.ui(ui, &mut Shell);
                }
            },
            None,
        );
    h.run_steps(6);
    open_icon_packs(&mut h);
    (h, sent, told)
}

/// Opens Settings and its Icon packs category: Settings is a page with a navigation rail.
fn open_icon_packs(h: &mut H) {
    h.get_by_label("Settings").click();
    h.run_steps(4);
    h.get_all_by_role_and_label(Role::Button, "Icon packs")
        .find(|node| node.rect().top() > 62.0)
        .expect("the Icon packs category in the navigation rail")
        .click();
    h.run_steps(4);
}

/// Opens the import window from Settings.
fn open_import(h: &mut H) {
    h.get_by_label("Import icon pack…").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Import icon pack…").click();
    h.run_steps(4);
}

/// Types `text` into a field, again when the first try does not stick, and fails when none does.
fn type_into(h: &mut H, label: &str, text: &str) {
    for _ in 0..5 {
        h.get_by_role_and_label(Role::TextInput, label).scroll_to_me();
        h.run_steps(2);
        h.get_by_role_and_label(Role::TextInput, label).click();
        h.run_steps(2);
        h.get_by_role_and_label(Role::TextInput, label).type_text(text);
        h.run_steps(2);
        if h.get_by_role_and_label(Role::TextInput, label).value().as_deref() == Some(text) {
            return;
        }
    }
    let shown = h.get_by_role_and_label(Role::TextInput, label).value();
    panic!("the field {label:?} holds {shown:?} after 5 tries, not {text:?}");
}

fn import_is_open(h: &H) -> bool {
    h.query_by_role_and_label(Role::TextInput, "Pack name").is_some()
}

/// Fills a name, chooses a file for VectorCraft and clicks Import.
fn start_import(h: &mut H, name: &str) {
    type_into(h, "Pack name", name);
    choose(h, "VectorCraft", "C:/icons/v.png");
    h.get_by_label("Import").click();
    h.run_steps(3);
}

/// Settings with Neon chosen as the icon style: the panel offers "Edit…" and "Remove…".
fn harness_neon() -> (H, Sent, Told) {
    let neon = artcraft_launcher_core::IconStyle::Pack("imported/neon".into());
    harness_in_settings(Settings { notify: false, icon_style: neon, ..Default::default() })
}

/// Chooses Neon in the panel's cells, so "Edit…" and "Remove…" act on it.
fn choose_neon(h: &mut H) {
    h.get_by_label("Neon").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Neon").click();
    h.run_steps(3);
}

fn settings_is_open(h: &H) -> bool {
    h.query_by_label("Import icon pack…").is_some()
}

#[test]
fn edit_and_remove_show_only_for_a_chosen_imported_pack() {
    let _turn = serial();
    let (mut h, _sent, _told) = harness_in_settings(Settings { notify: false, ..Default::default() });
    assert!(h.query_by_label("Edit…").is_none(), "Default is no imported pack");
    assert!(h.query_by_label("Remove…").is_none());
    h.get_by_label("Initial dark").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Initial dark").click();
    h.run_steps(3);
    assert!(h.query_by_label("Edit…").is_none(), "a bundled pack cannot be edited");
    assert!(h.query_by_label("Remove…").is_none(), "a bundled pack cannot be removed");
    choose_neon(&mut h);
    h.get_by_label("Edit…");
    h.get_by_label("Remove…");
}

#[test]
fn edit_and_remove_show_in_a_wide_window_too() {
    let _turn = serial();
    let (mut h, _sent, _told) = harness_neon();
    h.set_size(egui::vec2(1300.0, 1200.0));
    h.run_steps(4);
    h.get_by_label("Edit…");
    h.get_by_label("Remove…");
    h.get_by_label("Import icon pack…");
}

#[test]
fn removing_an_imported_pack_asks_first() {
    let _turn = serial();
    let (mut h, sent, _told) = harness_neon();
    ask_removal(&mut h);
    h.get_by_label("Remove Neon? Apps that use it go back to the default icon.");
    assert!(!sent.borrow().iter().any(|c| matches!(c, Command::RemoveIconPack { .. })), "nothing is sent before the answer");
    // Escape answers the question, it does not close Settings.
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(settings_is_open(&h), "Escape closed Settings");
    assert!(h.query_by_label("Keep pack").is_none());
    h.get_by_label("Remove…").click();
    h.run_steps(3);
    h.get_by_label("Keep pack").click();
    h.run_steps(3);
    assert!(!sent.borrow().iter().any(|c| matches!(c, Command::RemoveIconPack { .. })));
    h.get_by_label("Remove…").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Remove pack").click();
    h.run_steps(3);
    assert!(sent.borrow().iter().any(|c| matches!(c, Command::RemoveIconPack { pack, .. } if pack == "imported/neon")), "{:?}", sent.borrow());
}

#[test]
fn saving_changes_to_an_imported_pack_names_the_pack() {
    let _turn = serial();
    let (mut h, sent, _told) = harness_neon();
    open_edit(&mut h);
    choose(&mut h, "VectorCraft", "C:/icons/v.png");
    h.get_by_label("Save").click();
    h.run_steps(3);
    assert!(sent.borrow().iter().any(|c| matches!(
        c,
        Command::ImportIconPack { pack: Some(pack), label, files, .. }
            if pack == "imported/neon" && label == "Neon" && files == &[("vectorcraft".to_string(), "C:/icons/v.png".to_string())]
    )));
}

/// Opens the import window for the chosen pack with "Edit…".
fn open_edit(h: &mut H) {
    h.get_by_label("Edit…").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Edit…").click();
    h.run_steps(4);
}

#[test]
fn edit_opens_the_window_for_that_pack_without_a_pack_choice_or_removal() {
    let _turn = serial();
    let (mut h, _sent, _told) = harness_neon();
    open_edit(&mut h);
    h.get_by_label("Edit icon pack");
    assert!(h.query_by_label("Import icon pack").is_none(), "the title says Edit");
    assert_eq!(h.get_by_role_and_label(Role::TextInput, "Pack name").value().as_deref(), Some("Neon"));
    h.get_by_role_and_label(Role::Button, "Save");
    assert!(h.query_by_role_and_label(Role::Button, "Import").is_none(), "an edit saves, it does not import");
    assert!(h.query_by_role_and_label(Role::ComboBox, "Icon pack").is_none(), "no pack dropdown");
    assert!(h.query_by_label("Remove pack").is_none(), "no remove button in the window");
    assert!(h.get_by_role_and_label(Role::TextInput, "Pack name").is_focused(), "the name takes focus on open");
}

#[test]
fn import_always_opens_empty_even_right_after_an_edit() {
    let _turn = serial();
    let (mut h, _sent, _told) = harness_neon();
    open_edit(&mut h);
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert!(!import_is_open(&h));
    open_import(&mut h);
    h.get_by_label("Import icon pack");
    assert!(h.query_by_label("Edit icon pack").is_none());
    assert_eq!(h.get_by_role_and_label(Role::TextInput, "Pack name").value().as_deref().unwrap_or(""), "");
    h.get_by_role_and_label(Role::Button, "Import");
    assert!(h.query_by_role_and_label(Role::Button, "Save").is_none());
    assert!(h.query_by_role_and_label(Role::ComboBox, "Icon pack").is_none(), "no pack dropdown");
    assert!(h.query_by_label("Remove pack").is_none());
}

#[test]
fn an_edit_of_a_pack_that_is_removed_meanwhile_becomes_a_new_pack() {
    let _turn = serial();
    let (mut h, sent, _told) = harness_neon();
    open_edit(&mut h);
    h.get_by_label("Edit icon pack");
    icons::set_imported(Vec::new());
    h.run_steps(3);
    h.get_by_label("Import icon pack");
    assert!(h.query_by_label("Edit icon pack").is_none(), "the window still edits a pack that is gone");
    assert_eq!(h.get_by_role_and_label(Role::TextInput, "Pack name").value().as_deref().unwrap_or(""), "");
    h.get_by_role_and_label(Role::Button, "Import");
    // Importing now makes a new pack; it never names the vanished one.
    type_into(&mut h, "Pack name", "Fresh");
    choose(&mut h, "VectorCraft", "C:/icons/v.png");
    h.get_by_label("Import").click();
    h.run_steps(3);
    assert!(sent.borrow().iter().any(|c| matches!(c, Command::ImportIconPack { pack: None, label, .. } if label == "Fresh")), "{:?}", sent.borrow());
}

#[test]
fn the_keyboard_reaches_edit_and_remove_and_focus_comes_back() {
    let _turn = serial();
    let (mut h, _sent, _told) = harness_neon();
    h.get_by_label("Edit…").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    h.get_by_label("Edit icon pack");
    // Escape closes the window; focus returns to the button that opened it.
    h.key_press(egui::Key::Escape);
    h.run_steps(4);
    assert!(!import_is_open(&h));
    assert!(h.get_by_label("Edit…").is_focused(), "focus returns to Edit…");
    h.get_by_label("Remove…").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    assert!(h.get_by_label("Keep pack").is_focused(), "the question opens on Keep pack");
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    assert!(h.get_by_label("Remove…").is_focused(), "after Keep pack focus is back on Remove…");
}

#[test]
fn a_removal_waits_for_its_answer_in_the_panel() {
    let _turn = serial();
    let (mut h, sent, told) = harness_neon();
    let removal = start_removal(&mut h, &sent);
    // The pack's own buttons go away with it: focus waits on the import button.
    assert!(h.get_by_label("Import icon pack…").is_focused(), "after Remove pack focus is on Import icon pack…");
    // Success is told once, and the buttons wait until then.
    assert!(h.get_by_label("Edit…").accesskit_node().is_disabled(), "Edit… waits for the answer");
    assert!(h.get_by_label("Remove…").accesskit_node().is_disabled(), "Remove… waits for the answer");
    told.borrow_mut().push(Event::IconPacksChanged { request: Some(removal), result: Ok(None) });
    h.run_steps(4);
    assert_eq!(h.query_all_by_label("Icon pack removed.").count(), 1);
}

#[test]
fn a_refused_removal_is_a_toast_with_its_reason_and_frees_the_buttons() {
    let _turn = serial();
    let (mut h, sent, told) = harness_neon();
    let removal = start_removal(&mut h, &sent);
    told.borrow_mut().push(Event::IconPacksChanged { request: Some(removal), result: Err("the registry is locked".into()) });
    h.run_steps(4);
    assert_eq!(h.query_all_by_label_contains("the registry is locked").count(), 1);
    assert!(h.query_by_role(Role::Alert).is_some(), "the reason is a toast");
    assert!(!h.get_by_label("Edit…").accesskit_node().is_disabled());
    assert!(!h.get_by_label("Remove…").accesskit_node().is_disabled());
}

#[test]
fn a_removal_after_a_cancelled_import_is_not_taken_for_the_imports_answer() {
    let _turn = serial();
    let (mut h, sent, told) = harness_neon();
    open_import(&mut h);
    start_import(&mut h, "Probe");
    let import = last_request(&sent);
    // The user stops waiting for the import, then removes a pack from the panel.
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert!(!import_is_open(&h));
    let removal = start_removal(&mut h, &sent);
    assert_ne!(removal, import, "the panel and the window number their requests together");
    told.borrow_mut().push(Event::IconPacksChanged { request: Some(removal), result: Ok(None) });
    h.run_steps(4);
    h.get_by_label("Icon pack removed.");
    assert!(h.query_by_label("Icon pack saved.").is_none(), "the removal's answer is not the import's");
}

/// Opens the removal question in the panel.
fn ask_removal(h: &mut H) {
    h.get_by_label("Remove…").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Remove…").click();
    h.run_steps(4);
    h.get_by_label("Keep pack");
}

#[test]
fn closing_settings_answers_the_remove_question_with_keep() {
    let _turn = serial();
    let (mut h, sent, _told) = harness_neon();
    ask_removal(&mut h);
    h.get_by_label("Done").click();
    h.run_steps(4);
    assert!(!settings_is_open(&h));
    h.get_by_label("Settings").click();
    h.run_steps(4);
    assert!(h.query_by_label("Keep pack").is_none(), "the question does not come back unasked");
    h.get_by_label("Remove…");
    assert!(!sent.borrow().iter().any(|c| matches!(c, Command::RemoveIconPack { .. })), "nothing was removed");
}

#[test]
fn another_settings_category_answers_the_remove_question_with_keep() {
    let _turn = serial();
    let (mut h, sent, _told) = harness_neon();
    h.set_size(egui::vec2(1300.0, 1200.0));
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "Icon packs").click();
    h.run_steps(4);
    ask_removal(&mut h);
    h.get_by_role_and_label(Role::Button, "Appearance").click();
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "Icon packs").click();
    h.run_steps(4);
    assert!(h.query_by_label("Keep pack").is_none(), "the question does not come back unasked");
    h.get_by_label("Remove…");
    assert!(!sent.borrow().iter().any(|c| matches!(c, Command::RemoveIconPack { .. })), "nothing was removed");
}

/// The number the window gave the last import or removal it sent.
fn last_request(sent: &Sent) -> u64 {
    let request = sent.borrow().iter().rev().find_map(|c| match c {
        Command::ImportIconPack { request, .. } | Command::RemoveIconPack { request, .. } => Some(*request),
        _ => None,
    });
    request.expect("the window sent an import or a removal")
}

fn saved(request: u64, id: &str) -> Event {
    Event::IconPacksChanged { request: Some(request), result: Ok(Some(id.into())) }
}

#[test]
fn an_answer_to_an_earlier_window_does_not_close_a_new_one() {
    let _turn = serial();
    let (mut h, sent, told) = harness_with(Settings { notify: false, ..Default::default() });
    start_import(&mut h, "First");
    let first = last_request(&sent);
    // The user gives up waiting, and opens the window again.
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert!(!import_is_open(&h));
    open_import(&mut h);
    start_import(&mut h, "Second");
    assert_eq!(sent.borrow().iter().filter(|c| matches!(c, Command::ImportIconPack { .. })).count(), 2);
    assert_ne!(last_request(&sent), first, "each command has a number of its own");
    // The first request finishes now: it is not the new window's answer.
    told.borrow_mut().push(saved(first, "imported/first"));
    h.run_steps(4);
    assert!(import_is_open(&h), "the answer to the first window's request left the second window open");
    h.get_by_label("Saving the icon pack…");
    told.borrow_mut().push(saved(last_request(&sent), "imported/second"));
    h.run_steps(4);
    assert!(!import_is_open(&h), "the window's own answer closes it");
}

#[test]
fn a_failure_after_the_window_closed_is_a_toast() {
    let _turn = serial();
    let (mut h, sent, told) = harness_with(Settings { notify: false, ..Default::default() });
    start_import(&mut h, "Probe");
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert!(!import_is_open(&h));
    told.borrow_mut().push(Event::IconPacksChanged { request: Some(last_request(&sent)), result: Err("VectorCraft: not a PNG file".into()) });
    h.run_steps(4);
    assert!(h.query_by_role(Role::Alert).is_some(), "nobody shows the failure but a toast");
}

#[test]
fn a_save_answered_after_the_window_closed_is_a_toast() {
    let _turn = serial();
    let (mut h, sent, told) = harness_with(Settings { notify: false, ..Default::default() });
    start_import(&mut h, "Probe");
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert!(!import_is_open(&h));
    assert!(h.query_by_label("Icon pack saved.").is_none());
    told.borrow_mut().push(saved(last_request(&sent), "imported/probe"));
    h.run_steps(4);
    h.get_by_label("Icon pack saved.");
}

#[test]
fn the_windows_footer_notice_is_a_polite_live_region() {
    let _turn = serial();
    let (mut h, _sent, _told) = harness_with(Settings { notify: false, ..Default::default() });
    h.get_by_label("Import").click();
    h.run_steps(3);
    let notice = h.get_by_label("The pack needs a name.");
    assert_eq!(notice.accesskit_node().live(), egui::accesskit::Live::Polite, "a screen reader announces the refusal");
}

#[test]
fn the_keyboard_chooses_a_tiles_file_and_clears_it() {
    let _turn = serial();
    let (mut h, _sent, _told) = harness_with(Settings { notify: false, ..Default::default() });
    *next_pick() = Some("C:/icons/v.png".into());
    h.get_by_role_and_label(Role::Button, &tile("VectorCraft")).focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    h.get_by_label("Chosen: v.png");
    assert_eq!(
        h.get_by_label("Files added for: VectorCraft").accesskit_node().live(),
        egui::accesskit::Live::Polite,
        "a screen reader hears that the file was taken"
    );
    // The choice can be taken back; focus goes back to the tile, not to nowhere.
    h.get_by_label("Clear the file for VectorCraft").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert!(h.query_by_label("Chosen: v.png").is_none(), "the tile keeps the app's own icon again");
    assert!(h.query_by_label("Clear the file for VectorCraft").is_none());
    assert!(h.get_by_role_and_label(Role::Button, &tile("VectorCraft")).is_focused());
}

#[test]
fn the_remove_question_focuses_its_safe_answer() {
    let _turn = serial();
    let (mut h, _sent, _told) = harness_neon();
    ask_removal(&mut h);
    assert!(h.get_by_label("Keep pack").is_focused(), "the question opens on Keep pack, not on Remove pack");
}

#[test]
fn an_answer_with_no_request_of_the_window_leaves_it_alone() {
    let _turn = serial();
    let (mut h, _sent, told) = harness_with(Settings { notify: false, ..Default::default() });
    told.borrow_mut().push(saved(1, "imported/other"));
    told.borrow_mut().push(Event::IconPacksChanged { request: None, result: Ok(None) });
    h.run_steps(4);
    assert!(import_is_open(&h));
    assert_eq!(h.query_all_by_label("Icon pack saved.").count(), 1, "only the answer with a request is told");
    assert!(h.query_by_label("Icon pack removed.").is_none(), "the start-up answer says nothing");
}

#[test]
fn a_refused_import_is_told_in_the_window_and_in_no_toast() {
    let _turn = serial();
    let (mut h, sent, told) = harness_with(Settings { notify: false, ..Default::default() });
    start_import(&mut h, "Probe");
    let request = Some(last_request(&sent));
    told.borrow_mut().push(Event::IconPacksChanged { request, result: Err("VectorCraft: the picture is 300 × 200 px, not square".into()) });
    h.run_steps(4);
    assert!(import_is_open(&h), "the window stays open with what was typed");
    assert_eq!(h.query_all_by_label_contains("not square").count(), 1, "the reason shows once, in the window");
    assert!(h.query_by_role(Role::Alert).is_none(), "no toast covers the window's buttons");
    h.get_by_label("Chosen: v.png");
    // The window is in reach: one click on Cancel closes it.
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert!(!import_is_open(&h), "the first click on Cancel closes the window");
}

#[test]
fn a_removed_pack_stops_being_the_chosen_style() {
    let _turn = serial();
    let neon = artcraft_launcher_core::IconStyle::Pack("imported/neon".into());
    let mut settings = Settings { notify: false, icon_style: neon.clone(), ..Default::default() };
    settings.app_icons.insert("vectorcraft".into(), neon.clone());
    let (mut h, sent, told) = harness_in_settings(settings);
    let request = start_removal(&mut h, &sent);
    assert!(sent.borrow().iter().any(|c| matches!(c, Command::RemoveIconPack { .. })));
    // Nothing changes before the backend says the pack is gone.
    assert_eq!(h.state().as_ref().unwrap().settings.icon_style, neon);
    told.borrow_mut().push(Event::IconPacksChanged { request: Some(request), result: Ok(None) });
    h.run_steps(4);
    let settings = &h.state().as_ref().unwrap().settings;
    assert_eq!(settings.icon_style, artcraft_launcher_core::IconStyle::Default);
    assert!(settings.app_icons.values().all(|style| *style != neon), "{:?}", settings.app_icons);
    // The chosen style is Default now: the panel offers no Edit or Remove.
    assert!(h.query_by_label("Edit…").is_none());
    assert!(h.query_by_label("Remove…").is_none());
}

/// Confirms the removal of the chosen Neon in the panel; returns the request number of the removal.
fn start_removal(h: &mut H, sent: &Sent) -> u64 {
    ask_removal(h);
    h.get_by_role_and_label(Role::Button, "Remove pack").click();
    h.run_steps(3);
    last_request(sent)
}

#[test]
fn a_removal_that_failed_but_took_the_pack_away_still_resets_the_style() {
    let _turn = serial();
    let (mut h, sent, told) = harness_neon();
    let neon = artcraft_launcher_core::IconStyle::Pack("imported/neon".into());
    assert_eq!(h.state().as_ref().unwrap().settings.icon_style, neon);
    let removal = start_removal(&mut h, &sent);
    // The backend wrote the row, could not delete the folder, and the registry lost the pack.
    icons::set_imported(Vec::new());
    told.borrow_mut().push(Event::IconPacksChanged { request: Some(removal), result: Err("couldn't delete the folder".into()) });
    h.run_steps(4);
    assert_eq!(h.state().as_ref().unwrap().settings.icon_style, artcraft_launcher_core::IconStyle::Default);
}

#[test]
fn a_removal_that_failed_and_kept_the_pack_keeps_the_style() {
    let _turn = serial();
    let (mut h, sent, told) = harness_neon();
    let neon = artcraft_launcher_core::IconStyle::Pack("imported/neon".into());
    let removal = start_removal(&mut h, &sent);
    told.borrow_mut().push(Event::IconPacksChanged { request: Some(removal), result: Err("the registry is locked".into()) });
    h.run_steps(4);
    assert_eq!(h.state().as_ref().unwrap().settings.icon_style, neon);
}

#[test]
fn a_removal_answered_with_no_window_open_is_told_in_a_toast() {
    let _turn = serial();
    let (mut h, sent, told) = harness_neon();
    let removal = start_removal(&mut h, &sent);
    assert!(!import_is_open(&h));
    assert!(h.query_by_label("Icon pack removed.").is_none());
    told.borrow_mut().push(Event::IconPacksChanged { request: Some(removal), result: Ok(None) });
    h.run_steps(4);
    h.get_by_label("Icon pack removed.");
}

#[test]
fn a_removal_answered_while_the_window_is_open_is_told_in_a_toast() {
    let _turn = serial();
    let (mut h, sent, told) = harness_neon();
    let removal = start_removal(&mut h, &sent);
    // The user opens the window before the backend answers.
    open_import(&mut h);
    told.borrow_mut().push(Event::IconPacksChanged { request: Some(removal), result: Ok(None) });
    h.run_steps(4);
    assert!(import_is_open(&h));
    h.get_by_label("Icon pack removed.");
}

#[test]
fn a_removal_answered_while_the_window_is_open_still_resets_the_style() {
    let _turn = serial();
    let (mut h, sent, told) = harness_neon();
    let removal = start_removal(&mut h, &sent);
    // The user opens the window before the backend answers.
    open_import(&mut h);
    assert!(import_is_open(&h));
    told.borrow_mut().push(Event::IconPacksChanged { request: Some(removal), result: Ok(None) });
    h.run_steps(4);
    assert_eq!(h.state().as_ref().unwrap().settings.icon_style, artcraft_launcher_core::IconStyle::Default);
    assert!(import_is_open(&h), "an answer to the removal leaves the open window open");
}

#[test]
fn a_tile_scrolled_out_of_view_takes_no_drop() {
    let _turn = serial();
    #[derive(Debug)]
    struct Dropped;
    impl egui::DroppedFile for Dropped {
        fn path(&self) -> &std::path::Path {
            std::path::Path::new("C:/x/art.png")
        }
        fn bytes(&self) -> Result<Vec<u8>, String> {
            Err("never read".into())
        }
    }
    let (mut h, _sent, _told) = harness_with(Settings { notify: false, ..Default::default() });
    // A short window: the last tile in view pushes the first one out of the scrolled body.
    h.set_size(egui::vec2(1180.0, 640.0));
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, &tile("SoundCraft")).scroll_to_me();
    h.run_steps(4);
    let first = h.get_by_role_and_label(Role::Button, &tile("PhotoCraft")).rect();
    let hero = h.get_by_label("Import icon pack").rect();
    assert!(first.max.y < hero.max.y + 40.0, "the first tile is scrolled up under the window's header");
    h.event(egui::Event::PointerMoved(first.center()));
    h.input_mut().dropped_files.push(Arc::new(Dropped));
    h.run_steps(3);
    h.get_by_label("Not matched to an app: art.png");
    assert!(h.query_by_label("Chosen: art.png").is_none(), "the hidden tile took the file");
}

/// 500 pictures that fit no app list their names in the footer. The list is bounded, so Import
/// and Cancel stay inside the window.
#[test]
fn a_long_list_of_unmatched_files_leaves_import_and_cancel_in_reach() {
    let _turn = serial();
    #[derive(Debug)]
    struct Dropped(std::path::PathBuf);
    impl egui::DroppedFile for Dropped {
        fn path(&self) -> &std::path::Path {
            &self.0
        }
        fn bytes(&self) -> Result<Vec<u8>, String> {
            Err("never read".into())
        }
    }
    let (mut h, _sent, _told) = harness_with(Settings { notify: false, ..Default::default() });
    h.set_size(egui::vec2(1180.0, 640.0));
    h.run_steps(4);
    for n in 0..500 {
        h.input_mut().dropped_files.push(Arc::new(Dropped(std::path::PathBuf::from(format!("C:/x/unknown-picture-{n}.png")))));
    }
    h.run_steps(6);
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1180.0, 640.0));
    for name in ["Import", "Cancel"] {
        let rect = h.get_by_role_and_label(Role::Button, name).rect();
        assert!(screen.contains_rect(rect), "{name} is at {rect:?}, outside the window {screen:?}");
    }
}

#[test]
fn a_reopened_window_starts_at_the_top() {
    let _turn = serial();
    let (mut h, _sent, _told) = harness_with(Settings { notify: false, ..Default::default() });
    let top = h.get_by_role_and_label(Role::TextInput, "Pack name").rect().min.y;
    h.get_by_role_and_label(Role::Button, &tile("SoundCraft")).scroll_to_me();
    h.run_steps(4);
    assert!(h.get_by_role_and_label(Role::TextInput, "Pack name").rect().min.y < top, "the body scrolled");
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    open_import(&mut h);
    assert_eq!(h.get_by_role_and_label(Role::TextInput, "Pack name").rect().min.y, top, "the window opens at its top, not where it was left");
}

#[test]
fn the_pictures_of_an_old_registry_generation_are_freed() {
    let _turn = serial();
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(16, 16, image::Rgba([200, 40, 60, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let pack = || ImportedPack { id: "imported/neon".into(), label: "Neon".into(), art: vec![("photocraft".into(), Arc::from(png.clone()))] };
    let ctx = egui::Context::default();
    let style = artcraft_launcher_core::IconStyle::Pack("imported/neon".into());
    let textures = || ctx.tex_manager().read().num_allocated();
    let none = textures();
    icons::set_imported(vec![pack()]);
    let _ = artcraft_launcher_ui_egui::icons::app_image(&ctx, "photocraft", &style, false);
    let one = textures();
    assert!(one > none, "the grey copy is a texture");
    // An import replaces the pack: the registry has a new generation, and the picture a new copy.
    icons::set_imported(vec![pack()]);
    let _ = artcraft_launcher_ui_egui::icons::app_image(&ctx, "photocraft", &style, false);
    assert!(textures() > one, "the new generation draws its own copy");
    artcraft_launcher_ui_egui::icons::forget_stale_imported(&ctx);
    assert_eq!(textures(), one, "only the current generation's copy is kept");
    icons::set_imported(Vec::new());
}

/// A solid-colour square PNG at `path`.
fn write_png(path: &std::path::Path, side: u32, rgb: [u8; 3]) {
    image::RgbaImage::from_pixel(side, side, image::Rgba([rgb[0], rgb[1], rgb[2], 255])).save(path).unwrap();
}

/// The window against a real backend, not a fake that records commands: what the window sends
/// is what the backend must accept.
mod real_backend {
    use super::*;
    use artcraft_launcher_native::backend::test_support::icon_pack_backend;

    fn rig(root: &std::path::Path) -> H {
        artcraft_launcher_ui_egui::i18n::set_test_lang(artcraft_launcher_ui_egui::i18n::Lang::EN);
        icons::set_imported(Vec::new());
        let mut backend = Some(icon_pack_backend(root));
        egui_kittest::HarnessBuilder::default()
            .with_accessibility_check(true)
            .with_render_cursor(false)
            .with_context_setup(|ctx| {
                artcraft_launcher_ui_egui::framework::install_headless(ctx);
                artcraft_launcher_ui_egui::theme::install_fonts(ctx, None);
                egui_extras::install_image_loaders(ctx);
                artcraft_launcher_ui_egui::theme::apply(ctx, artcraft_launcher_ui_egui::theme::ThemeChoice::Dark);
            })
            .with_size(egui::vec2(1180.0, 1200.0))
            .build_ui_state(
                move |ui, state: &mut Option<LauncherUi>| {
                    if let Some(backend) = backend.take() {
                        *state = Some(LauncherUi::new(ui.ctx(), Box::new(backend), Settings { notify: false, ..Default::default() }));
                    }
                    if let Some(launcher) = state {
                        launcher.logic(ui.ctx(), &mut Shell);
                        launcher.ui(ui, &mut Shell);
                    }
                },
                None,
            )
    }

    fn has_file(dir: &std::path::Path, name: &str) -> bool {
        std::fs::read_dir(dir).into_iter().flatten().flatten().any(|e| e.file_name() == name || (e.path().is_dir() && has_file(&e.path(), name)))
    }

    #[test]
    fn what_the_window_sends_is_what_the_backend_accepts() {
        let _turn = serial();
        let base = std::env::temp_dir().join(format!("artcraft-icon-import-contract-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (root, src) = (base.join("root"), base.join("src"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&src).unwrap();
        let picture = src.join("art.png");
        write_png(&picture, 256, [200, 40, 60]);
        let path = picture.to_string_lossy().replace('\\', "/");

        let mut h = rig(&root);
        h.run_steps(6);
        open_icon_packs(&mut h);
        h.get_by_label("Import icon pack…").scroll_to_me();
        h.run_steps(3);
        h.get_by_label("Import icon pack…").click();
        h.run_steps(4);
        type_into(&mut h, "Pack name", "Contract probe");
        choose(&mut h, "PhotoCraft", &path);
        h.get_by_label("Import").click();
        // The backend runs its jobs on this thread: its answer is there on the next frames.
        h.run_steps(4);
        assert!(h.query_by_role_and_label(Role::TextInput, "Pack name").is_none(), "the window closes once the backend saved the pack");
        assert!(has_file(&root, "photocraft.png"), "the pack's picture is on disk");
        assert!(icons::packs().iter().any(|p| p.is_imported() && &*p.label == "Contract probe"), "the registry lists the pack");
        // Back on Settings: the Icon packs picker offers the new pack.
        h.run_steps(3);
        h.get_by_label("Contract probe");
        drop(h);
        let _ = std::fs::remove_dir_all(&base);
    }
}

/// 32 imported packs, each with a 60-character label.
fn long_packs() {
    let packs = (0..32)
        .map(|i| ImportedPack {
            id: format!("imported/p{i:02}"),
            label: format!("Pack {i:02} {}", "w".repeat(52)),
            art: vec![("photocraft".into(), Arc::from(&[][..]))],
        })
        .collect();
    icons::set_imported(packs);
}

/// Every pack cell of the Icon packs panel lies between the panel's left edge (its Import button)
/// and the right edge of the page's centre column, which is where the context card begins.
fn assert_cells_inside_the_panel(h: &mut H, screen_width: f32) {
    h.get_by_label("Import icon pack…").scroll_to_me();
    h.run_steps(4);
    let left = h.get_by_label("Import icon pack…").rect().min.x;
    // The panel ends where the context card beside it begins (its heading sits 20 px inside the
    // card). A window too narrow for that card stacks it under the panel (its heading is then not
    // right of the panel), and the window's edge ends the panel; in the wide window the card must
    // be there, or this check would only compare with the window.
    let card = h.query_all_by_label("ArtCraft Launcher").map(|n| n.rect().min.x - 20.0).find(|edge| *edge > left);
    assert!(card.is_some() || screen_width < 640.0, "the context card beside the panel is missing at {screen_width}");
    let right = card.unwrap_or(screen_width);
    let cells: Vec<_> =
        h.query_all_by_role(Role::Button).filter(|n| n.accesskit_node().label().is_some_and(|l| l.starts_with("Pack "))).map(|n| n.rect()).collect();
    assert_eq!(cells.len(), 32, "every pack has a cell");
    for cell in cells {
        assert!(cell.min.x >= left - 0.5 && cell.max.x <= right + 0.5, "the cell {cell:?} leaves the panel [{left}, {right}]");
    }
}

#[test]
fn thirty_two_packs_stay_inside_the_settings_panel() {
    let _turn = serial();
    let (mut h, _sent) = harness();
    long_packs();
    h.get_by_label("Cancel").click();
    h.run_steps(4);
    assert_cells_inside_the_panel(&mut h, 1180.0);
    // A narrow window: a label wider than the panel is cut by its cell.
    h.set_size(egui::vec2(420.0, 1200.0));
    h.run_steps(6);
    assert_cells_inside_the_panel(&mut h, 420.0);
    h.set_size(egui::vec2(1180.0, 1200.0));
    h.run_steps(6);
    let last = format!("Pack 31 {}", "w".repeat(52));
    h.get_by_role_and_label(Role::Button, &last).scroll_to_me();
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, &last).click();
    h.run_steps(3);
    assert_eq!(h.state().as_ref().unwrap().settings.icon_style, artcraft_launcher_core::IconStyle::Pack("imported/p31".into()));
    icons::set_imported(Vec::new());
}

fn installed(app: &str) -> Event {
    let name = artcraft_launcher_core::CraftApp::by_id(app).map_or(app, |a| a.name);
    Event::Detected {
        app: app.into(),
        installed: Some(Installed {
            version: version::parse("0.4.0"),
            source: InstallSource::MacApp,
            location: format!("/Applications/{name}.app"),
            package: None,
            externally_managed: false,
            origin: None,
            installation: None,
        }),
    }
}

/// Opens the "App icon" submenu of `app`'s menu.
fn open_app_icon_menu(h: &mut H, app: &str) {
    let more = format!("More actions for {app}");
    h.get_by_label(&more).scroll_to_me();
    h.run_steps(3);
    h.get_by_label(&more).click();
    h.run_steps(3);
    h.get_by_label("App icon").click();
    h.run_steps(3);
}

#[test]
fn an_apps_menu_lists_only_packs_with_its_picture() {
    let _turn = serial();
    let (mut h, _sent, told) = harness_with(Settings { notify: false, ..Default::default() });
    let pack = |id: &str, label: &str, app: &str| ImportedPack { id: id.into(), label: label.into(), art: vec![(app.into(), Arc::from(&[][..]))] };
    icons::set_imported(vec![pack("imported/photo", "Photo only", "photocraft"), pack("imported/light", "Light only", "lightcraft")]);
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    told.borrow_mut().extend([installed("photocraft"), installed("lightcraft")]);
    h.run_steps(4);
    open_app_icon_menu(&mut h, "LightCraft");
    assert!(h.query_by_label("Light only").is_some(), "LightCraft's menu lists the pack that has its picture");
    assert!(h.query_by_label("Photo only").is_none(), "LightCraft's menu lists a pack with no picture for it");
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    open_app_icon_menu(&mut h, "PhotoCraft");
    assert!(h.query_by_label("Photo only").is_some(), "PhotoCraft's menu lists the pack that has its picture");
    assert!(h.query_by_label("Light only").is_none(), "PhotoCraft's menu lists a pack with no picture for it");
    icons::set_imported(Vec::new());
}

/// A file the window system hands over, never read.
#[derive(Debug)]
struct Dropped(&'static str);
impl egui::DroppedFile for Dropped {
    fn path(&self) -> &std::path::Path {
        std::path::Path::new(self.0)
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        Err("never read".into())
    }
}

#[test]
fn a_drop_during_an_import_changes_nothing() {
    let _turn = serial();
    let (mut h, sent, told) = harness_with(Settings { notify: false, ..Default::default() });
    start_import(&mut h, "Probe");
    h.get_by_label("Saving the icon pack…");
    h.input_mut().dropped_files.push(Arc::new(Dropped("C:/x/photocraft.png")));
    h.run_steps(3);
    // The backend refuses: the window stays open and shows what it holds.
    told.borrow_mut().push(Event::IconPacksChanged { request: Some(last_request(&sent)), result: Err("VectorCraft: not a PNG file".into()) });
    h.run_steps(4);
    assert!(import_is_open(&h));
    assert!(h.query_by_label("Files added for: PhotoCraft").is_none(), "the drop was announced, but the import did not save it");
    assert!(h.query_by_label("Chosen: photocraft.png").is_none(), "the window shows a tile that the import did not save");
    h.get_by_label("Chosen: v.png");
}

#[test]
fn the_windows_pack_name_waits_for_the_answer() {
    let _turn = serial();
    let (mut h, _sent, _told) = harness_neon();
    open_edit(&mut h);
    h.get_by_label("Save").click();
    h.run_steps(3);
    h.get_by_label("Saving the icon pack…");
    assert!(
        h.get_by_role_and_label(Role::TextInput, "Pack name").accesskit_node().is_read_only_or_disabled(),
        "the pack's name can change while its save waits"
    );
}
