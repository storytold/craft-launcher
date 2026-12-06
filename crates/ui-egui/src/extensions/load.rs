//! Catalog loading for the Extensions page.
//!
//! The first load shows the page the backend saved on an earlier launch, if there is one, and
//! asks for a fresh one behind it. The saved listings stay in sight until the fresh page
//! arrives and then give way to it in one step; a refresh that fails leaves them in place.
//! Without a saved page the load waits behind a spinner, as before. A fresh first page is
//! handed back to the backend to keep for next time; later pages are never kept.
use artcraft_launcher_core::extensions::CatalogPage;
use artcraft_launcher_core::protocol::Backend;

use super::Extensions;

impl Extensions {
    pub fn load(&mut self, ctx: &egui::Context, backend: &dyn Backend) {
        if !self.seeded {
            self.seeded = true;
            if self.page.is_none()
                && self.offset == 0
                && let Some(saved) = backend.saved_extension_catalog()
            {
                self.page = Some(Ok(saved));
                self.refreshing = true;
            }
        }
        if (self.page.is_none() || self.refreshing) && self.pending.is_none() {
            self.request_started = crate::perf::now_ms();
            match backend.extension_catalog(self.offset) {
                Ok(rx) => self.pending = Some(rx),
                Err(message) => self.arrived(Err(message), backend),
            }
        }
        if let Some(rx) = &self.pending {
            let result = match rx.try_recv() {
                Ok(result) => result,
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(100));
                    return;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Err(tl!("Connection lost").to_owned()),
            };
            self.pending = None;
            crate::perf::record("event.extensions.request", crate::perf::now_ms() - self.request_started);
            self.arrived(result, backend);
        }
    }

    /// Takes the answer to a request. A fresh first page replaces the saved one and is kept
    /// for the next launch.
    fn arrived(&mut self, result: Result<CatalogPage, String>, backend: &dyn Backend) {
        let refreshing = std::mem::take(&mut self.refreshing);
        match result {
            Ok(page) => {
                // An empty first page is kept too: it replaces listings that are gone, and the
                // backend reads an empty copy back as no copy.
                if self.offset == 0 {
                    backend.save_extension_catalog(&page);
                }
                self.page = Some(Ok(page));
            }
            // shortcut: a failed refresh keeps the saved listings and says nothing; add a
            // "could not refresh" note (a new translated string) if stale listings mislead.
            Err(_) if refreshing => {}
            Err(message) => self.page = Some(Err(message)),
        }
    }

    /// Previous and Next: starts over at `offset`. A reply still on its way belongs to the old
    /// offset, so it is dropped with the rest.
    pub(super) fn turn_to(&mut self, offset: u32) {
        self.offset = offset;
        self.page = None;
        self.refreshing = false;
        self.pending = None;
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::mpsc::{SyncSender, sync_channel};

    use artcraft_launcher_core::extensions::{CatalogPage, CatalogReply, Listing, Publisher};
    use artcraft_launcher_core::protocol::{Backend, Capabilities, Command, Event};
    use egui_kittest::kittest::Queryable;

    use super::Extensions;

    /// What the fake backend holds: a saved page, and the requests the test answers by hand.
    #[derive(Default)]
    struct Store {
        saved: Option<CatalogPage>,
        /// One sender per request, with the offset asked for.
        asked: Vec<(u32, SyncSender<Result<CatalogPage, String>>)>,
        /// The names in each page handed back to keep.
        kept: Vec<Vec<String>>,
    }

    #[derive(Clone, Default)]
    struct Fake(Rc<RefCell<Store>>);

    impl Backend for Fake {
        fn send(&mut self, _command: Command) {}
        fn poll(&mut self) -> Vec<Event> {
            Vec::new()
        }
        fn capabilities(&self) -> Capabilities {
            Capabilities { manage_apps: false, reveal_label: "Show", self_update: false, desktop_shortcuts: false }
        }
        fn platform(&self) -> Option<artcraft_launcher_core::Platform> {
            None
        }
        fn now(&self) -> i64 {
            0
        }
        fn extension_catalog(&self, offset: u32) -> Result<CatalogReply, String> {
            let (tx, rx) = sync_channel(1);
            self.0.borrow_mut().asked.push((offset, tx));
            Ok(rx)
        }
        fn saved_extension_catalog(&self) -> Option<CatalogPage> {
            self.0.borrow_mut().saved.take()
        }
        fn save_extension_catalog(&self, catalog: &CatalogPage) {
            self.0.borrow_mut().kept.push(catalog.items.iter().map(|item| item.name.clone()).collect());
        }
    }

    fn page(name: &str, next_offset: Option<u32>) -> CatalogPage {
        let listing = Listing {
            details: Default::default(),
            name: name.into(),
            summary: String::new(),
            namespace: Publisher { handle: "studio".into(), display_name: "Studio".into() },
            path_slug: name.to_lowercase(),
            compatibility: Vec::new(),
        };
        CatalogPage { items: vec![listing], next_offset, total: Some(1) }
    }

    fn shown(backend: &Fake) -> egui_kittest::Harness<'static, Extensions> {
        let backend = backend.clone();
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(crate::framework::install_headless)
            .with_size(egui::vec2(400.0, 700.0))
            .allow_missing_glyphs()
            .build_ui_state(move |ui, extensions: &mut Extensions| extensions.show(ui, &backend), Extensions::default());
        harness.run_steps(3);
        harness
    }

    fn lists(harness: &egui_kittest::Harness<'_, Extensions>, name: &str) -> bool {
        harness.query_all_by_label(&format!("craft.ing ↗ · {name}")).next().is_some()
    }

    fn answer(backend: &Fake, request: usize, reply: Result<CatalogPage, String>) {
        let sent = backend.0.borrow().asked[request].1.send(reply);
        assert!(sent.is_ok(), "the page still waits for request {request}");
    }

    #[test]
    fn a_saved_page_shows_until_the_fresh_one_replaces_it() {
        let backend = Fake::default();
        backend.0.borrow_mut().saved = Some(page("Saved", None));
        let mut harness = shown(&backend);
        assert!(lists(&harness, "Saved"), "the saved listing shows while the request is out");
        assert_eq!(backend.0.borrow().asked.len(), 1, "one request for a fresh page");
        answer(&backend, 0, Ok(page("Fresh", None)));
        harness.run_steps(3);
        assert!(lists(&harness, "Fresh") && !lists(&harness, "Saved"), "the fresh page takes its place");
        assert_eq!(backend.0.borrow().kept, [["Fresh"]], "and is kept for the next launch");
        assert_eq!(backend.0.borrow().asked.len(), 1, "nothing more is asked for");
    }

    /// A catalog that has emptied must not come back from the saved copy on the next launch.
    #[test]
    fn an_empty_fresh_page_replaces_the_saved_copy() {
        let backend = Fake::default();
        backend.0.borrow_mut().saved = Some(page("Saved", None));
        let mut harness = shown(&backend);
        answer(&backend, 0, Ok(CatalogPage { items: Vec::new(), next_offset: None, total: Some(0) }));
        harness.run_steps(3);
        assert!(!lists(&harness, "Saved"), "the listing that is gone leaves the page");
        assert_eq!(backend.0.borrow().kept, [Vec::<String>::new()], "and the empty page is handed back to keep");
    }

    #[test]
    fn a_refresh_that_fails_keeps_the_saved_listings() {
        let backend = Fake::default();
        backend.0.borrow_mut().saved = Some(page("Saved", None));
        let mut harness = shown(&backend);
        answer(&backend, 0, Err("offline".into()));
        harness.run_steps(3);
        assert!(lists(&harness, "Saved"), "the saved listing stays");
        assert!(harness.query_by_label("offline").is_none(), "with no error in its place");
        assert!(backend.0.borrow().kept.is_empty(), "and nothing overwrites the saved page");
        assert_eq!(backend.0.borrow().asked.len(), 1, "the failed refresh is not asked for again");
    }

    /// The saved page is the first one. A reply for it that lands after Next was pressed must
    /// not be shown as the next page, and a later page must not be kept in its place.
    #[test]
    fn a_later_page_is_never_kept_and_drops_a_reply_for_the_page_before() {
        let backend = Fake::default();
        backend.0.borrow_mut().saved = Some(page("Saved", Some(24)));
        let mut harness = shown(&backend);
        harness.get_by_label("Next").click();
        harness.run_steps(3);
        // The first request went with its page, so this answer has nowhere to land.
        let _ = backend.0.borrow().asked[0].1.send(Ok(page("Late", Some(24))));
        harness.run_steps(3);
        assert!(!lists(&harness, "Late"), "the old reply is not shown as the new page");
        let offset = backend.0.borrow().asked[1].0;
        assert_eq!(offset, 24, "the second request is for the next page");
        answer(&backend, 1, Ok(page("Second", None)));
        harness.run_steps(3);
        assert!(lists(&harness, "Second"));
        assert!(backend.0.borrow().kept.is_empty(), "only a first page is kept");
    }
}
