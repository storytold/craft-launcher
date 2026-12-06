//! Catalog loading for the Extensions page.
//!
//! The first load shows the catalog the backend saved on an earlier launch, if there is one, and
//! asks for a fresh one behind it. The saved listings stay in sight until the whole fresh catalog
//! has arrived, then give way to it in one step; a refresh that fails leaves them in place.
//! Without a saved catalog the page fills as each request lands. A whole catalog read from the
//! first page on is handed back to the backend to keep for next time.
use artcraft_launcher_core::extensions::CatalogPage;
use artcraft_launcher_core::protocol::Backend;

use super::Extensions;

/// The offset to ask for next, or `None` when `held` is whole or failed. Discover ranks and
/// groups the whole catalog, so loading follows `next_offset` until the catalog ends or 240
/// listings are held; past that the Previous and Next buttons page.
fn wanted(held: &Option<Result<CatalogPage, String>>, offset: u32) -> Option<u32> {
    match held {
        None => Some(offset),
        Some(Ok(page)) => page.next_offset.filter(|next| *next as usize >= offset as usize + page.items.len() && page.items.len() < 240),
        Some(Err(_)) => None,
    }
}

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
        // The body draws what `page` holds so far, so without a saved catalog the ranking can
        // change as a later page lands.
        let held = if self.refreshing { &mut self.incoming } else { &mut self.page };
        let mut settled = false;
        if let Some(offset) = wanted(held, self.offset)
            && self.pending.is_none()
        {
            self.request_started = crate::perf::now_ms();
            self.load_started.get_or_insert(self.request_started);
            match backend.extension_catalog(offset) {
                Ok(rx) => self.pending = Some(rx),
                Err(message) => {
                    *held = Some(Err(message));
                    settled = true;
                }
            }
        }
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(Ok(mut more)) => match &mut *held {
                    Some(Ok(page)) => {
                        // An empty page ends the catalog, whatever offset it names next.
                        page.next_offset = if more.items.is_empty() { None } else { more.next_offset };
                        page.total = more.total.or(page.total);
                        page.items.append(&mut more.items);
                    }
                    _ => *held = Some(Ok(more)),
                },
                Ok(Err(message)) => *held = Some(Err(message)),
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(100));
                    return;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => *held = Some(Err(tl!("Connection lost").to_owned())),
            }
            self.pending = None;
            let now = crate::perf::now_ms();
            crate::perf::record("event.extensions.request", now - self.request_started);
            crate::perf::record("event.extensions.since_first_request", now - self.load_started.unwrap_or(now));
            ctx.request_repaint();
            settled = true;
        }
        if settled {
            self.settle(backend);
        }
    }

    /// Runs after a reply or a refusal. Once nothing more is wanted, the fresh catalog replaces
    /// the saved one, and a whole catalog from the first page on is kept for the next launch.
    fn settle(&mut self, backend: &dyn Backend) {
        let held = if self.refreshing { &self.incoming } else { &self.page };
        if wanted(held, self.offset).is_some() {
            return;
        }
        if self.refreshing {
            self.refreshing = false;
            match self.incoming.take() {
                Some(Ok(fresh)) => self.page = Some(Ok(fresh)),
                // shortcut: a failed refresh keeps the saved listings and says nothing; add a
                // "could not refresh" note (a new translated string) if stale listings mislead.
                _ => return,
            }
        }
        if self.offset == 0
            && let Some(Ok(page)) = &self.page
        {
            backend.save_extension_catalog(page);
        }
    }

    /// Previous and Next: starts over at `offset`. A reply still on its way belongs to the old
    /// offset, so it is dropped with the rest.
    pub(super) fn turn_to(&mut self, offset: u32) {
        self.offset = offset;
        self.page = None;
        self.incoming = None;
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
            .build_ui_state(
                move |ui, extensions: &mut Extensions| {
                    extensions.toolbar(ui);
                    extensions.body(ui, &backend);
                },
                Extensions::default(),
            );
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
}
