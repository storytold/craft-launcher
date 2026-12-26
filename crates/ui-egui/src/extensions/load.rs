//! Catalog loading for the Extensions page.
//!
//! The first load shows the catalog the backend saved on an earlier launch, if there is one, and
//! asks for a fresh one behind it. The saved listings stay in sight until the whole fresh catalog
//! has arrived, then give way to it in one step; a refresh that fails leaves them in place, with
//! the reason and Retry under them.
//! Without a saved catalog the page fills as each request lands. A whole catalog read from the
//! first page on is handed back to the backend to keep for next time.
//! The covers of the featured listings come apart from the catalog (`featured`), so no page waits
//! for them; they are applied to the listings held when they land, and to each page after that.
//!
//! Invariants: a window is the listings from `offset` on, loaded by at most [`MAX_REQUESTS`]
//! requests and closed once it holds [`WINDOW`] listings. A reply must name a next offset past the
//! one its request asked for, however few listings it brought, and an empty reply always ends
//! the catalog, so the offsets asked for only rise and none is asked for twice. A failure after listings arrived keeps them: loading halts
//! until Retry, and a halted window is never saved as a whole catalog.
use artcraft_launcher_core::extensions::CatalogPage;
use artcraft_launcher_core::protocol::Backend;

use super::Extensions;

/// Discover ranks and groups what it holds, so loading follows `next_offset` until the catalog
/// ends or this many listings are held; past that the Previous and Next buttons page.
const WINDOW: usize = 240;

/// The most requests one window may send. Whole pages fill a window in ten; the rest is room for
/// short pages, and a catalog that hands out less stops here with Next still offered.
const MAX_REQUESTS: u32 = 20;

/// Makes `page`, the reply to a request for offset `asked`, safe to page from: an empty page
/// ends the catalog whatever offset it names next, and so does a next offset that is not past
/// `asked`. The count of listings plays no part, so a short page cannot hide a cursor that
/// stands still.
fn bounded(page: &mut CatalogPage, asked: u32) {
    if page.items.is_empty() || page.next_offset.is_some_and(|next| next <= asked) {
        page.next_offset = None;
    }
}

impl Extensions {
    /// The offset to ask for next, or `None` when the window is whole, failed, halted or has
    /// used up its requests.
    fn wanted(&self) -> Option<u32> {
        if self.halted || self.requests >= MAX_REQUESTS {
            return None;
        }
        match if self.refreshing { &self.incoming } else { &self.page } {
            None => Some(self.offset),
            Some(Ok(page)) => page.next_offset.filter(|_| page.items.len() < WINDOW),
            Some(Err(_)) => None,
        }
    }

    pub fn load(&mut self, ctx: &egui::Context, backend: &dyn Backend) {
        if !self.seeded {
            self.seeded = true;
            if self.page.is_none()
                && self.offset == 0
                && let Some(mut saved) = backend.saved_extension_catalog()
            {
                bounded(&mut saved, 0);
                self.page = Some(Ok(saved));
                self.bump_catalog();
                self.refreshing = true;
            }
        }
        if self.covers.poll(ctx) {
            if let Some(Ok(page)) = &mut self.page {
                self.covers.apply(page);
                self.bump_catalog();
            }
            if let Some(Ok(page)) = &mut self.incoming {
                self.covers.apply(page);
            }
            // A whole catalog kept before the covers landed is kept again with them.
            if !self.refreshing && self.pending.is_none() {
                self.settle(backend);
            }
        }
        // The body draws what `page` holds so far, so without a saved catalog the ranking can
        // change as a later page lands.
        let mut settled = false;
        if self.pending.is_none()
            && let Some(offset) = self.wanted()
        {
            self.requests += 1;
            if self.requests == 1 {
                self.covers.ask(backend);
            }
            self.asked = offset;
            self.request_started = crate::perf::now_ms();
            self.load_started.get_or_insert(self.request_started);
            match backend.extension_catalog(offset) {
                Ok(rx) => self.pending = Some(rx),
                Err(message) => {
                    self.fail(message);
                    settled = true;
                }
            }
        }
        if let Some(rx) = &self.pending {
            let reply = match rx.try_recv() {
                Ok(reply) => reply,
                // The backend wakes the UI when the reply arrives or its channel closes.
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Err(tl!("Connection lost").to_owned()),
            };
            self.pending = None;
            match reply {
                Ok(more) => self.take(more),
                Err(message) => self.fail(message),
            }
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

    /// Adds a reply to the window being loaded.
    fn take(&mut self, mut more: CatalogPage) {
        bounded(&mut more, self.asked);
        let visible_changed = !self.refreshing;
        let held = if self.refreshing { &mut self.incoming } else { &mut self.page };
        match held {
            Some(Ok(page)) => {
                page.next_offset = more.next_offset;
                page.total = more.total.or(page.total);
                page.items.append(&mut more.items);
            }
            _ => *held = Some(Ok(more)),
        }
        if let Some(Ok(page)) = held {
            self.covers.apply(page);
        }
        if visible_changed {
            self.bump_catalog();
        }
    }

    /// A request was refused or failed. Listings already in sight stay there and loading halts,
    /// with the message and Retry under them: the saved catalog is not paged on from its own
    /// cursor, and a fresh window keeps what it has. Only a window with nothing to show becomes
    /// the error.
    fn fail(&mut self, message: String) {
        if self.refreshing {
            // Still a refresh, with nothing fresh held: Retry asks from the first page again,
            // not from the saved catalog's cursor.
            self.incoming = None;
            self.halted = true;
            self.failure = Some(message);
        } else if matches!(&self.page, Some(Ok(page)) if !page.items.is_empty()) {
            self.halted = true;
            self.failure = Some(message);
        } else {
            self.page = Some(Err(message));
            self.bump_catalog();
        }
    }

    /// Runs after a reply or a refusal. Once nothing more is wanted, the fresh catalog replaces
    /// the saved one, and a whole catalog from the first page on is kept for the next launch.
    fn settle(&mut self, backend: &dyn Backend) {
        if self.halted || self.wanted().is_some() {
            return;
        }
        if self.refreshing {
            self.refreshing = false;
            let Some(Ok(fresh)) = self.incoming.take() else {
                return;
            };
            self.page = Some(Ok(fresh));
            self.bump_catalog();
        }
        // A window the request limit cut short is less than loading can hold, so it does not
        // replace the copy kept from a fuller load.
        if self.offset == 0
            && let Some(Ok(page)) = &self.page
            && (page.next_offset.is_none() || page.items.len() >= WINDOW)
        {
            backend.save_extension_catalog(page);
        }
    }

    /// More of the window on show is on its way: a request is out, or the next one is due. What
    /// is held so far is not yet all there is to list or search. A refresh behind the saved
    /// catalog does not count: the saved listings are a whole catalog.
    pub(crate) fn more_pending(&self) -> bool {
        !self.refreshing && (self.pending.is_some() || (self.page.is_some() && self.wanted().is_some()))
    }

    /// Why loading stopped with only part of the window held, until Retry. A refresh that failed
    /// is not one: the saved catalog it leaves in place is whole.
    pub(crate) fn part_failure(&self) -> Option<&str> {
        self.failure.as_deref().filter(|_| !self.refreshing)
    }

    /// Retry: asks again from where loading stopped. Listings already held stay; a window that
    /// failed before any arrived starts over.
    pub(crate) fn retry(&mut self) {
        if matches!(self.page, Some(Err(_))) {
            self.page = None;
            self.bump_catalog();
        }
        self.halted = false;
        self.failure = None;
        self.requests = 0;
    }

    /// Next: opens the window that starts at `next` and remembers where this one started.
    pub(super) fn forward(&mut self, next: u32) {
        self.earlier.push(self.offset);
        self.turn_to(next);
    }

    /// Previous: reopens the window Next left, at the offset it really started from.
    pub(super) fn back(&mut self) {
        if let Some(offset) = self.earlier.pop() {
            self.turn_to(offset);
        }
    }

    /// Starts over at `offset`. A reply still on its way belongs to the old offset, so it is
    /// dropped with the rest.
    fn turn_to(&mut self, offset: u32) {
        self.offset = offset;
        self.page = None;
        self.bump_catalog();
        self.incoming = None;
        self.refreshing = false;
        self.pending = None;
        self.halted = false;
        self.failure = None;
        self.requests = 0;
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
        /// When set, every request is answered at once with what this returns for its offset.
        serve: Option<fn(u32) -> CatalogPage>,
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
            if let Some(serve) = self.0.borrow().serve {
                tx.send(Ok(serve(offset))).map_err(|error| error.to_string())?;
            }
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

    fn listing(name: &str) -> Listing {
        Listing {
            details: Default::default(),
            name: name.into(),
            summary: String::new(),
            namespace: Publisher { handle: "studio".into(), display_name: "Studio".into() },
            path_slug: name.to_lowercase(),
            compatibility: Vec::new(),
        }
    }

    fn page(name: &str, next_offset: Option<u32>) -> CatalogPage {
        CatalogPage { items: vec![listing(name)], next_offset, total: Some(1), apart: Vec::new() }
    }

    /// Calls `load` often enough for every reply already sent to land and be followed.
    fn loaded(extensions: &mut Extensions, backend: &Fake) {
        let ctx = egui::Context::default();
        for _ in 0..60 {
            extensions.load(&ctx, backend);
        }
    }

    fn names(extensions: &Extensions) -> Vec<&str> {
        match &extensions.page {
            Some(Ok(page)) => page.items.iter().map(|item| item.name.as_str()).collect(),
            _ => Vec::new(),
        }
    }

    fn offsets(backend: &Fake) -> Vec<u32> {
        backend.0.borrow().asked.iter().map(|(offset, _)| *offset).collect()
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
        answer(&backend, 0, Ok(CatalogPage { items: Vec::new(), next_offset: None, total: Some(0), apart: Vec::new() }));
        harness.run_steps(3);
        assert!(!lists(&harness, "Saved"), "the listing that is gone leaves the page");
        assert_eq!(backend.0.borrow().kept, [Vec::<String>::new()], "and the empty page is handed back to keep");
    }

    #[test]
    fn a_refresh_that_fails_keeps_the_saved_listings() {
        let backend = Fake::default();
        // The saved page names a next offset, as one kept by an earlier version can.
        backend.0.borrow_mut().saved = Some(page("Saved", Some(1)));
        let mut harness = shown(&backend);
        answer(&backend, 0, Err("offline".into()));
        harness.run_steps(3);
        assert!(lists(&harness, "Saved"), "the saved listing stays");
        assert!(harness.query_by_label("offline").is_some(), "with the reason under it");
        assert!(backend.0.borrow().kept.is_empty(), "and nothing overwrites the saved page");
        assert_eq!(offsets(&backend), [0], "nothing pages on from the saved page's own cursor");
        // Retry is a refresh again: it asks from the first page, and the fresh catalog then
        // takes the saved one's place.
        harness.get_by_label("Retry").click();
        harness.run_steps(3);
        assert_eq!(offsets(&backend), [0, 0]);
        answer(&backend, 1, Ok(page("Fresh", None)));
        harness.run_steps(3);
        assert!(lists(&harness, "Fresh") && !lists(&harness, "Saved"));
    }

    /// A catalog of 300 listings in pages of 24, named by their offsets.
    fn long(offset: u32) -> CatalogPage {
        let end = (offset + 24).min(300);
        CatalogPage {
            items: (offset..end).map(|at| listing(&at.to_string())).collect(),
            next_offset: (end < 300).then_some(end),
            total: Some(300),
            apart: Vec::new(),
        }
    }

    #[test]
    fn previous_reopens_the_window_next_left() {
        let backend = Fake::default();
        backend.0.borrow_mut().serve = Some(long);
        let mut extensions = Extensions::default();
        loaded(&mut extensions, &backend);
        let first = names(&extensions).len();
        let next = extensions.page.as_ref().and_then(|page| page.as_ref().ok()).and_then(|page| page.next_offset);
        assert_eq!(next, Some(first as u32), "the first window stops short of the catalog's end and names where the next starts");
        extensions.forward(first as u32);
        loaded(&mut extensions, &backend);
        assert_eq!(names(&extensions).first().copied(), Some(first.to_string().as_str()), "Next opens the listings after the first window");
        assert!(names(&extensions).len() < first, "and this last window is a short one");
        extensions.back();
        loaded(&mut extensions, &backend);
        assert_eq!(names(&extensions).first().copied(), Some("0"), "Previous starts where the first window started");
        assert_eq!(names(&extensions).len(), first, "and holds the same listings again");
        assert!(extensions.earlier.is_empty(), "with no window before it to go back to");
    }

    #[test]
    fn an_empty_first_reply_ends_the_catalog_whatever_it_names_next() {
        let backend = Fake::default();
        let mut extensions = Extensions::default();
        loaded(&mut extensions, &backend);
        answer(&backend, 0, Ok(CatalogPage { items: Vec::new(), next_offset: Some(0), total: None, apart: Vec::new() }));
        loaded(&mut extensions, &backend);
        assert_eq!(offsets(&backend), [0], "the empty page is not asked for again");
        assert!(matches!(&extensions.page, Some(Ok(page)) if page.next_offset.is_none()), "and no Next is offered from it");
    }

    #[test]
    fn a_reply_that_names_an_offset_already_held_ends_the_loading() {
        let backend = Fake::default();
        let mut extensions = Extensions::default();
        loaded(&mut extensions, &backend);
        answer(&backend, 0, Ok(page("A", Some(1))));
        loaded(&mut extensions, &backend);
        answer(&backend, 1, Ok(page("B", Some(1))));
        loaded(&mut extensions, &backend);
        assert_eq!(names(&extensions), ["A", "B"]);
        assert_eq!(offsets(&backend), [0, 1], "offset 1 is not asked for a second time");
    }

    /// Short pages leave the count of listings far behind the cursor, so only the cursor itself
    /// can show that it stopped moving.
    #[test]
    fn a_short_page_that_repeats_its_cursor_ends_the_loading() {
        let backend = Fake::default();
        backend.0.borrow_mut().serve = Some(|offset| page(&offset.to_string(), Some(24)));
        let mut extensions = Extensions::default();
        loaded(&mut extensions, &backend);
        assert_eq!(offsets(&backend), [0, 24], "offset 24 is asked for once, though it names itself next");
        assert_eq!(names(&extensions), ["0", "24"], "both short pages are held");
        assert!(matches!(&extensions.page, Some(Ok(page)) if page.next_offset.is_none()), "and no Next leads back to the same page");
    }

    #[test]
    fn a_catalog_that_never_ends_stops_after_a_bounded_number_of_requests() {
        let backend = Fake::default();
        // One listing a page, for ever.
        backend.0.borrow_mut().serve =
            Some(|offset| CatalogPage { items: vec![listing(&offset.to_string())], next_offset: Some(offset + 1), total: None, apart: Vec::new() });
        let mut extensions = Extensions::default();
        loaded(&mut extensions, &backend);
        let asked = offsets(&backend).len();
        assert!(asked < 60, "loading stopped of its own accord: {asked} requests");
        assert_eq!(names(&extensions).len(), asked, "every reply's listing is held");
        assert!(matches!(&extensions.page, Some(Ok(page)) if page.next_offset == Some(asked as u32)), "and Next still leads on");
        assert!(backend.0.borrow().kept.is_empty(), "a window cut short by the limit does not replace the kept catalog");
    }

    #[test]
    fn a_failed_continuation_keeps_the_listings_and_retry_asks_from_where_it_stopped() {
        let backend = Fake::default();
        let mut extensions = Extensions::default();
        loaded(&mut extensions, &backend);
        answer(&backend, 0, Ok(page("A", Some(1))));
        loaded(&mut extensions, &backend);
        answer(&backend, 1, Err("offline".into()));
        loaded(&mut extensions, &backend);
        assert_eq!(names(&extensions), ["A"], "the first page stays in sight");
        assert_eq!(extensions.failure.as_deref(), Some("offline"), "with the reason held for the page to show");
        assert_eq!(offsets(&backend), [0, 1], "nothing is asked again until Retry");
        assert!(backend.0.borrow().kept.is_empty(), "and half a catalog is not kept as a whole one");
        extensions.retry();
        loaded(&mut extensions, &backend);
        assert_eq!(offsets(&backend), [0, 1, 1], "Retry asks for the page that failed, not the first");
        answer(&backend, 2, Ok(page("B", None)));
        loaded(&mut extensions, &backend);
        assert_eq!(names(&extensions), ["A", "B"]);
        assert_eq!(backend.0.borrow().kept, [["A", "B"]], "the whole catalog is kept once it has all arrived");
    }

    #[test]
    fn the_page_shows_a_failed_continuation_under_the_listings_with_retry() {
        let backend = Fake::default();
        let mut harness = shown(&backend);
        answer(&backend, 0, Ok(page("First", Some(1))));
        harness.run_steps(3);
        answer(&backend, 1, Err("offline".into()));
        harness.run_steps(3);
        assert!(lists(&harness, "First"), "the listing stays");
        assert!(harness.query_by_label("offline").is_some(), "the reason shows");
        harness.get_by_label("Retry").click();
        harness.run_steps(3);
        assert_eq!(offsets(&backend), [0, 1, 1], "Retry asks for the failed page again");
    }

    #[test]
    fn waiting_on_catalog_or_featured_replies_does_not_poll_for_repaints() {
        let backend = Fake::default();
        let mut extensions = Extensions::default();
        let ctx = egui::Context::default();
        let mut frame = || {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| extensions.load(ui.ctx(), &backend));
            output.textures_delta.clear();
            output.viewport_output.get(&egui::ViewportId::ROOT).map_or(std::time::Duration::MAX, |v| v.repaint_delay)
        };
        // Let initial layout and the frame that sends the request settle.
        frame();
        frame();
        for _ in 0..3 {
            let delay = frame();
            assert!(delay > std::time::Duration::from_secs(1), "in-flight extension catalog polled for repaints: {delay:?}");
        }
        assert_eq!(offsets(&backend), [0]);
    }
}
