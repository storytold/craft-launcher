//! The OCR page: engine models and language packs that every Craft app reading text from images
//! shares (craft-launcher#1821). Packs install into the shared OCR folder
//! ([`artcraft_launcher_core::ocr`]); an online service is chosen in AI connections instead.
//! Desktop only: the web build has no folder to install into.

use std::collections::BTreeMap;
use std::sync::mpsc::TryRecvError;

use artcraft_launcher_core::ocr::{Folder, InstallReply, PINNED, Pack, PackState};
use artcraft_launcher_core::protocol::Backend;
use egui::{RichText, Ui};

use crate::i18n::fmt;
use crate::theme::Tokens;
use crate::widgets;

/// What the page asks the launcher to do after it is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OcrAction {
    /// Open Settings ▸ AI connections, where an online OCR service is chosen.
    OpenAiConnections,
}

#[derive(Default)]
pub(crate) struct OcrTab {
    /// The shared folder as last read; `None` until the page first shows or after a change.
    folder: Option<Result<Folder, String>>,
    /// Installs running, by pack name.
    installing: BTreeMap<&'static str, InstallReply>,
    /// The pack whose removal waits for a second click.
    confirm_remove: Option<String>,
    /// The last result, announced to screen readers: (text, is an error).
    status: Option<(String, bool)>,
    /// `status` holds install results the page hasn't drawn yet. Installs finish while other
    /// pages show, so later results join these instead of replacing them.
    status_unseen: bool,
}

impl OcrTab {
    /// Picks up finished installs. The launcher calls it every frame, whether or not the page
    /// shows, so [`OcrTab::busy`] ends when the last install does.
    pub(crate) fn poll(&mut self, ctx: &egui::Context) {
        let mut done = Vec::new();
        for (name, reply) in &self.installing {
            match reply.try_recv() {
                Ok(result) => done.push((*name, result)),
                Err(TryRecvError::Disconnected) => done.push((*name, Err(tl!("The install stopped without an answer.").to_owned()))),
                Err(TryRecvError::Empty) => {}
            }
        }
        // Every install that finished since the last pass is announced, failures included.
        let mut results = Vec::new();
        let mut failed = false;
        for (name, result) in done {
            self.installing.remove(name);
            let label = Pack::by_name(name).map_or(name, |p| p.label);
            results.push(match result {
                Ok(()) => fmt(tl!("Installed {pack}."), &[("pack", label)]),
                Err(why) => {
                    failed = true;
                    fmt(tl!("{pack} wasn't installed: {why}"), &[("pack", label), ("why", &why)])
                }
            });
            self.folder = None;
        }
        if !results.is_empty() {
            if self.status_unseen
                && let Some((earlier, earlier_failed)) = self.status.take()
            {
                results.insert(0, earlier);
                failed |= earlier_failed;
            }
            self.status = Some((results.join(" "), failed));
            self.status_unseen = true;
        }
        if !self.installing.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
    }

    /// An install is running: quitting now would cut it short.
    pub(crate) fn busy(&self) -> bool {
        !self.installing.is_empty()
    }

    /// The page is opening: read the folder again, since another Craft app may have changed it.
    pub(crate) fn opened(&mut self) {
        self.folder = None;
    }

    pub(crate) fn ui(&mut self, ui: &mut Ui, backend: &dyn Backend, ai_connections: bool) -> Option<OcrAction> {
        let t = Tokens::get(ui.ctx());
        self.poll(ui.ctx());
        if self.folder.is_none() {
            self.folder = Some(backend.ocr_folder());
        }
        let mut action = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.label(RichText::new(tl!("Text recognition engines and language packs")).size(18.0).strong().color(t.ink_strong));
            ui.label(
                RichText::new(tl!(
                    "Every Craft app that reads text from images uses the packs installed here, so each app's own download stays small. Install only the languages you read."
                ))
                .color(t.muted),
            );
            ui.add_space(8.0);
            let folder = match &self.folder {
                Some(Ok(folder)) => folder.clone(),
                Some(Err(why)) => {
                    ui.label(RichText::new(why).color(t.muted));
                    if ui.button(tl!("Retry")).clicked() {
                        self.folder = None;
                    }
                    Folder::default()
                }
                None => Folder::default(),
            };
            if !folder.dir.is_empty() {
                ui.label(RichText::new(fmt(tl!("Folder: {path}"), &[("path", &folder.dir)])).small().color(t.muted));
            }
            if let Some((text, error)) = &self.status {
                // Installs finish away from the focus: a live region reads the result out.
                let response = ui.label(RichText::new(text).color(if *error { t.accent } else { t.ink }));
                ui.ctx().accesskit_node_builder(response.id, |node| node.set_live(egui::accesskit::Live::Polite));
                self.status_unseen = false;
            }
            ui.add_space(12.0);
            for pack in PINNED {
                self.pack_row(ui, backend, pack, folder.state(pack), &t);
                widgets::rule(ui, 1.0);
            }
            self.own_packs(ui, backend, &folder, &t);
            ui.add_space(20.0);
            ui.label(RichText::new(tl!("Online OCR")).size(15.0).strong().color(t.ink_strong));
            ui.label(
                RichText::new(tl!(
                    "An online service can read pages instead of a pack on this computer. Pages are sent to that service, so apps only use one you choose, never on their own."
                ))
                .color(t.muted),
            );
            if ai_connections {
                if widgets::labelled_button(ui, tl!("Choose a service…"), tl!("Choose a service in AI connections"), widgets::Kind::Secondary, 160.0).clicked() {
                    action = Some(OcrAction::OpenAiConnections);
                }
            } else {
                ui.label(RichText::new(tl!("Online OCR services can't be chosen in this build yet.")).color(t.muted));
            }
        });
        action
    }

    fn pack_row(&mut self, ui: &mut Ui, backend: &dyn Backend, pack: &'static Pack, (state, skipped): (PackState, Option<&str>), t: &Tokens) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_max_width((ui.available_width() - 200.0).max(160.0));
                ui.label(RichText::new(pack.label).strong().color(t.ink));
                let details = fmt(
                    tl!("{engine} · {languages} · {size} · {licence}, {creator}"),
                    &[
                        ("engine", pack.engine),
                        ("languages", &pack.languages.join(", ")),
                        ("size", &widgets::human_bytes(pack.size())),
                        ("licence", pack.licence),
                        ("creator", pack.creator),
                    ],
                );
                ui.label(RichText::new(details).small().color(t.muted));
                let state_text = match state {
                    PackState::Available => tl!("Not installed").to_owned(),
                    PackState::Installed => tl!("Installed").to_owned(),
                    PackState::Different => tl!("Installed: a different version").to_owned(),
                    PackState::Damaged | PackState::Unreadable => fmt(tl!("Apps skip this folder: {why}"), &[("why", skipped.unwrap_or_default())]),
                };
                ui.label(RichText::new(state_text).small().color(t.muted));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.installing.contains_key(pack.name) {
                    ui.spinner().on_hover_text(tl!("Installing…"));
                    ui.label(RichText::new(tl!("Installing…")).color(t.muted));
                    return;
                }
                // Removing needs a manifest naming the folder, so an unreadable one is only replaced.
                if !matches!(state, PackState::Available | PackState::Unreadable) {
                    self.remove_button(ui, backend, pack.name, pack.label);
                }
                let (text, kind) = match state {
                    PackState::Available => (tl!("Install"), widgets::Kind::Primary),
                    PackState::Different | PackState::Damaged | PackState::Unreadable => (tl!("Replace"), widgets::Kind::Secondary),
                    PackState::Installed => return,
                };
                let label = fmt(tl!("{action} {pack}"), &[("action", text), ("pack", pack.label)]);
                if widgets::labelled_button(ui, text, &label, kind, 96.0).clicked() {
                    self.confirm_remove = None;
                    match backend.ocr_install(pack.name) {
                        Ok(reply) => {
                            self.installing.insert(pack.name, reply);
                            self.status = Some((fmt(tl!("Installing {pack}…"), &[("pack", pack.label)]), false));
                        }
                        Err(why) => self.status = Some((why, true)),
                    }
                }
            });
        });
        ui.add_space(6.0);
    }

    /// Packs in the folder that aren't on the list: put there by hand or by another app.
    fn own_packs(&mut self, ui: &mut Ui, backend: &dyn Backend, folder: &Folder, t: &Tokens) {
        let others: Vec<_> = folder.packs.iter().filter(|p| Pack::by_name(&p.folder).is_none()).collect();
        if others.is_empty() {
            return;
        }
        ui.add_space(16.0);
        ui.label(RichText::new(tl!("Other packs in the folder")).size(15.0).strong().color(t.ink_strong));
        for other in others {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - 120.0).max(160.0));
                    match &other.manifest {
                        Ok(m) => {
                            ui.label(RichText::new(m.label.as_deref().unwrap_or(&m.name)).strong().color(t.ink));
                            let details = fmt(
                                tl!("{engine} · {languages} · {size}"),
                                &[("engine", &m.engine), ("languages", &m.languages.join(", ")), ("size", &widgets::human_bytes(other.size))],
                            );
                            ui.label(RichText::new(details).small().color(t.muted));
                            if let Some(why) = &other.problem {
                                ui.label(RichText::new(fmt(tl!("Apps skip this folder: {why}"), &[("why", why)])).small().color(t.muted));
                            }
                        }
                        Err(why) => {
                            ui.label(RichText::new(&other.folder).strong().color(t.ink));
                            ui.label(RichText::new(fmt(tl!("Apps skip this folder: {why}"), &[("why", why)])).small().color(t.muted));
                        }
                    }
                });
                if other.manifest.is_ok() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = other.manifest.as_ref().ok().and_then(|m| m.label.clone()).unwrap_or_else(|| other.folder.clone());
                        self.remove_button(ui, backend, &other.folder, &label);
                    });
                }
            });
            widgets::rule(ui, 1.0);
        }
    }

    /// Remove, then "Remove for every app" to confirm, since every Craft app loses the pack.
    fn remove_button(&mut self, ui: &mut Ui, backend: &dyn Backend, name: &str, label: &str) {
        let confirming = self.confirm_remove.as_deref() == Some(name);
        let text = if confirming { tl!("Remove for every app") } else { tl!("Remove") };
        let accessible = fmt(tl!("{action} {pack}"), &[("action", text), ("pack", label)]);
        let width = widgets::button_width(ui, text, 96.0);
        if widgets::labelled_button(ui, text, &accessible, widgets::Kind::Secondary, width).clicked() {
            if !confirming {
                self.confirm_remove = Some(name.to_owned());
                return;
            }
            self.confirm_remove = None;
            self.status = Some(match backend.ocr_remove(name) {
                Ok(freed) => (fmt(tl!("Removed {pack}, freeing {size}."), &[("pack", label), ("size", &widgets::human_bytes(freed))]), false),
                Err(why) => (why, true),
            });
            self.folder = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use artcraft_launcher_core::ocr::{FolderPack, parse_manifest};
    use artcraft_launcher_core::protocol::{Capabilities, Command, Event};
    use std::cell::RefCell;

    /// An install's pack and answer, kept until the test sends it.
    type HeldReply = (String, std::sync::mpsc::SyncSender<Result<(), String>>, Result<(), String>);

    #[derive(Default)]
    struct Fake {
        folder: RefCell<Folder>,
        installs: RefCell<Vec<String>>,
        removes: RefCell<Vec<String>>,
        /// The pack whose install fails.
        failing: Option<&'static str>,
        /// Installs answer only when the test calls `finish`, rather than at once.
        held: Option<RefCell<Vec<HeldReply>>>,
    }

    impl Fake {
        fn finish(&self) {
            for (_, tx, result) in self.held.as_ref().map(|h| h.take()).unwrap_or_default() {
                let _ = tx.send(result);
            }
        }

        fn finish_one(&self, name: &str) {
            let Some(held) = &self.held else { return };
            let mut held = held.borrow_mut();
            if let Some(at) = held.iter().position(|(n, _, _)| n == name) {
                let (_, tx, result) = held.remove(at);
                let _ = tx.send(result);
            }
        }
    }

    impl Backend for Fake {
        fn ocr_folder(&self) -> Result<Folder, String> {
            Ok(self.folder.borrow().clone())
        }
        fn ocr_install(&self, name: &str) -> Result<InstallReply, String> {
            self.installs.borrow_mut().push(name.to_owned());
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            let result = if self.failing == Some(name) { Err("the download stopped".to_owned()) } else { Ok(()) };
            match &self.held {
                Some(held) => held.borrow_mut().push((name.to_owned(), tx, result)),
                None => drop(tx.send(result)),
            }
            Ok(rx)
        }
        fn ocr_remove(&self, name: &str) -> Result<u64, String> {
            self.removes.borrow_mut().push(name.to_owned());
            self.folder.borrow_mut().packs.retain(|p| p.folder != name);
            Ok(1)
        }
        fn send(&mut self, _command: Command) {}
        fn poll(&mut self) -> Vec<Event> {
            Vec::new()
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities { manage_apps: true, reveal_label: "Show", self_update: false, desktop_shortcuts: false }
        }
        fn platform(&self) -> Option<artcraft_launcher_core::Platform> {
            None
        }
        fn now(&self) -> i64 {
            0
        }
    }

    fn installed(pack: &Pack) -> FolderPack {
        FolderPack { folder: pack.name.to_owned(), manifest: parse_manifest(&pack.manifest()), problem: None, size: pack.size() }
    }

    fn harness(fake: Fake) -> egui_kittest::Harness<'static, (OcrTab, Fake)> {
        egui_kittest::Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(900.0, 1400.0))
            .allow_missing_glyphs()
            .build_ui_state(
                |ui, (tab, fake): &mut (OcrTab, Fake)| {
                    tab.ui(ui, fake, false);
                },
                (OcrTab::default(), fake),
            )
    }

    #[test]
    fn install_buttons_are_named_after_their_pack_and_start_an_install() {
        use egui_kittest::kittest::Queryable;
        let mut h = harness(Fake::default());
        h.run();
        let french = PINNED.iter().find(|p| p.name == "tesseract-fra").map(|p| p.label).unwrap_or_default();
        h.get_by_label(&format!("Install {french}")).click();
        h.run();
        assert_eq!(h.state().1.installs.borrow().as_slice(), ["tesseract-fra"]);
        assert!(h.query_by_label_contains(&format!("Installed {french}.")).is_some(), "the finished install must be announced");
    }

    #[test]
    fn removing_a_pack_takes_a_second_click() {
        use egui_kittest::kittest::Queryable;
        let pack = PINNED[0];
        let fake = Fake::default();
        fake.folder.borrow_mut().packs.push(installed(&pack));
        let mut h = harness(fake);
        h.run();
        assert!(h.query_by_label(&format!("Install {}", pack.label)).is_none(), "an installed pack offers no install");
        h.get_by_label(&format!("Remove {}", pack.label)).click();
        h.run();
        assert!(h.state().1.removes.borrow().is_empty(), "one click must not remove a pack every app uses");
        h.get_by_label(&format!("Remove for every app {}", pack.label)).click();
        h.run();
        assert_eq!(h.state().1.removes.borrow().as_slice(), [pack.name]);
        assert!(h.query_by_label(&format!("Install {}", pack.label)).is_some(), "the removed pack is offered again");
    }

    #[test]
    fn installs_that_finish_together_are_each_announced() {
        use egui_kittest::kittest::Queryable;
        let (fails, works) = (&PINNED[0], &PINNED[1]);
        let mut h = harness(Fake { failing: Some(fails.name), held: Some(RefCell::default()), ..Fake::default() });
        h.run();
        // While installs run the spinners keep repainting, so the frames are stepped.
        h.get_by_label(&format!("Install {}", fails.label)).click();
        h.run_steps(2);
        h.get_by_label(&format!("Install {}", works.label)).click();
        h.run_steps(2);
        assert_eq!(h.state().1.installs.borrow().len(), 2);
        // Both answer before the page's next pass.
        h.state().1.finish();
        h.run();
        assert!(h.query_by_label_contains(&format!("{} wasn't installed", fails.label)).is_some(), "the failure must not be lost");
        assert!(h.query_by_label_contains(&format!("Installed {}.", works.label)).is_some(), "nor the success");
    }

    #[test]
    fn a_failure_that_finishes_off_the_page_is_still_announced_on_it() {
        use egui_kittest::kittest::Queryable;
        let (fails, works) = (&PINNED[0], &PINNED[1]);
        let mut h = harness(Fake { failing: Some(fails.name), held: Some(RefCell::default()), ..Fake::default() });
        h.run();
        h.get_by_label(&format!("Install {}", fails.label)).click();
        h.run_steps(2);
        h.get_by_label(&format!("Install {}", works.label)).click();
        h.run_steps(2);
        // The launcher polls while another page shows: one install fails, a later one succeeds.
        let ctx = h.ctx.clone();
        h.state().1.finish_one(fails.name);
        h.state_mut().0.poll(&ctx);
        h.state().1.finish_one(works.name);
        h.state_mut().0.poll(&ctx);
        h.run();
        assert!(h.query_by_label_contains(&format!("{} wasn't installed", fails.label)).is_some(), "the failure must not be lost");
        assert!(h.query_by_label_contains(&format!("Installed {}.", works.label)).is_some());
    }

    #[test]
    fn a_pack_apps_skip_says_why_and_offers_only_what_will_work() {
        use egui_kittest::kittest::Queryable;
        let (missing, unreadable) = (PINNED[0], PINNED[1]);
        let fake = Fake::default();
        let custom = Pack { name: "my-pack", label: "My pack", ..PINNED[2] };
        for (pack, manifest, problem) in [
            (&missing, parse_manifest(&missing.manifest()), Some("text-detection.onnx is missing")),
            (&unreadable, Err("line 2: expected key = value".to_owned()), None),
            (&custom, parse_manifest(&custom.manifest()), Some("fra.traineddata is missing")),
        ] {
            fake.folder.borrow_mut().packs.push(FolderPack { manifest, problem: problem.map(str::to_owned), ..installed(pack) });
        }
        let mut h = harness(fake);
        h.run();
        for why in ["text-detection.onnx is missing", "expected key = value", "fra.traineddata is missing"] {
            assert!(h.query_by_label_contains(why).is_some(), "each row must say why apps skip it: {why}");
        }
        assert!(h.query_by_label(&format!("Remove {}", missing.label)).is_some(), "a pack with a missing file can be removed");
        assert!(h.query_by_label(&format!("Remove {}", custom.label)).is_some(), "so can one that isn't on the list");
        assert!(
            h.query_by_label(&format!("Remove {}", unreadable.label)).is_none(),
            "removing needs a readable manifest, so a button for it would always fail"
        );
        h.get_by_label(&format!("Replace {}", missing.label)).click();
        h.run();
        h.get_by_label(&format!("Replace {}", unreadable.label)).click();
        h.run();
        assert_eq!(h.state().1.installs.borrow().as_slice(), [missing.name, unreadable.name], "Replace repairs either");
    }

    #[test]
    fn an_install_keeps_the_launcher_busy_until_it_answers_even_off_the_page() {
        use egui_kittest::kittest::Queryable;
        let pack = &PINNED[1];
        let mut h = harness(Fake { held: Some(RefCell::default()), ..Fake::default() });
        h.run();
        h.get_by_label(&format!("Install {}", pack.label)).click();
        h.run_steps(2);
        assert!(h.state().0.busy(), "quitting now would cut the download short");
        h.state().1.finish();
        // The launcher polls every frame, whether or not the page is drawn.
        let ctx = h.ctx.clone();
        h.state_mut().0.poll(&ctx);
        assert!(!h.state().0.busy());
    }
}
