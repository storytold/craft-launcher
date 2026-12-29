//! The covers of the featured listings on the Extensions page.
//!
//! craft.ing's catalog names no cover; its featured list does. That list also describes each
//! project, so one past the listings the launcher loads is featured all the same. It is asked for
//! apart from the catalog, so listings show as soon as their page lands and the covers join them
//! when the list does. It is asked for with the first request of a window until it has been had
//! once, then kept and applied to every listing that arrives after it.
//!
//! Invariant: nothing here waits. Without the list the page is whole, only without covers.
use std::sync::mpsc::TryRecvError;

use artcraft_launcher_core::extensions::{CatalogPage, Featured, FeaturedReply};
use artcraft_launcher_core::protocol::Backend;

#[derive(Default)]
pub(super) struct Covers {
    list: Option<Featured>,
    reply: Option<FeaturedReply>,
}

impl Covers {
    /// Asks for the featured list, unless it is held or already on its way.
    pub(super) fn ask(&mut self, backend: &dyn Backend) {
        if self.list.is_none() && self.reply.is_none() {
            self.reply = backend.extension_featured();
        }
    }

    /// Takes the list if it has arrived. Returns whether it arrived just now.
    pub(super) fn poll(&mut self, ctx: &egui::Context) -> bool {
        let Some(reply) = &self.reply else { return false };
        match reply.try_recv() {
            Ok(list) => {
                self.list = Some(list);
                self.reply = None;
                ctx.request_repaint();
                true
            }
            // The backend wakes the UI when the featured list arrives or its channel closes.
            Err(TryRecvError::Empty) => false,
            Err(TryRecvError::Disconnected) => {
                self.reply = None;
                false
            }
        }
    }

    /// Gives the featured listings in `page` their covers, once the list is held.
    pub(super) fn apply(&self, page: &mut CatalogPage) {
        if let Some(list) = &self.list {
            page.apply_featured(list);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use artcraft_launcher_core::extensions::{CatalogPage, CatalogReply, Featured, FeaturedReply, Listing};
    use artcraft_launcher_core::protocol::{Backend, Capabilities, Command, Event};

    use super::super::Extensions;

    /// Answers each catalog request at once with one listing (`a`, then `b`), and hands out a
    /// featured list the test answers when it chooses.
    struct Slow {
        featured: RefCell<Option<FeaturedReply>>,
        /// For each catalog handed back to keep, whether each listing had a cover.
        kept: RefCell<Vec<Vec<bool>>>,
    }

    impl Backend for Slow {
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
            let id = if offset == 0 { "a" } else { "b" };
            let listing: Listing = serde_json::from_str(&format!(
                r#"{{"name":"{id}","summary":"","namespace":{{"handle":"studio","display_name":""}},"path_slug":"{id}","public_id":"{id}"}}"#
            ))
            .map_err(|error| error.to_string())?;
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            let page = CatalogPage { items: vec![listing], next_offset: (offset == 0).then_some(1), total: Some(2), apart: Vec::new() };
            tx.send(Ok(page)).map_err(|error| error.to_string())?;
            Ok(rx)
        }
        fn save_extension_catalog(&self, catalog: &CatalogPage) {
            self.kept.borrow_mut().push(catalog.items.iter().map(|item| item.cover_url().is_some()).collect());
        }
        fn extension_featured(&self) -> Option<FeaturedReply> {
            self.featured.borrow_mut().take()
        }
    }

    fn list() -> Featured {
        Featured::parse(
            br#"{"items":[{"thumbnail_url":"/a.png","project":{"public_id":"a"}},{"thumbnail_url":"/b.png","project":{"public_id":"b"}}]}"#,
        )
        .unwrap()
    }

    fn covers(extensions: &Extensions) -> Vec<bool> {
        match &extensions.page {
            Some(Ok(page)) => page.items.iter().map(|item| item.cover_url().is_some()).collect(),
            _ => Vec::new(),
        }
    }

    #[test]
    fn listings_show_before_the_featured_list_and_get_their_covers_when_it_lands() {
        let ctx = egui::Context::default();
        // The list lands after the first page: the listing in sight and the one still to come both get a cover.
        let (answer, reply) = std::sync::mpsc::sync_channel(1);
        let backend = Slow { featured: RefCell::new(Some(reply)), kept: Default::default() };
        let mut extensions = Extensions::default();
        extensions.load(&ctx, &backend);
        assert_eq!(covers(&extensions), [false], "the first page shows while the featured list is still on its way");
        answer.send(list()).unwrap();
        for _ in 0..4 {
            extensions.load(&ctx, &backend);
        }
        assert_eq!(covers(&extensions), [true, true]);
        assert_eq!(backend.kept.borrow().last(), Some(&vec![true, true]), "the catalog kept for next time has the covers");

        // The list lands after the whole catalog: the catalog is kept again, now with its covers.
        let (answer, reply) = std::sync::mpsc::sync_channel(1);
        let backend = Slow { featured: RefCell::new(Some(reply)), kept: Default::default() };
        let mut extensions = Extensions::default();
        for _ in 0..4 {
            extensions.load(&ctx, &backend);
        }
        assert_eq!((covers(&extensions), backend.kept.borrow().clone()), (vec![false, false], vec![vec![false, false]]));
        answer.send(list()).unwrap();
        extensions.load(&ctx, &backend);
        assert_eq!(covers(&extensions), [true, true]);
        assert_eq!(backend.kept.borrow().last(), Some(&vec![true, true]));

        // No list at all: the page is whole without covers.
        let (answer, reply) = std::sync::mpsc::sync_channel::<Featured>(1);
        drop(answer);
        let backend = Slow { featured: RefCell::new(Some(reply)), kept: Default::default() };
        let mut extensions = Extensions::default();
        for _ in 0..4 {
            extensions.load(&ctx, &backend);
        }
        assert_eq!(covers(&extensions), [false, false]);
    }

    #[test]
    fn waiting_on_featured_covers_does_not_poll_for_repaints() {
        let ctx = egui::Context::default();
        let (_answer, reply) = std::sync::mpsc::sync_channel(1);
        let backend = Slow { featured: RefCell::new(Some(reply)), kept: Default::default() };
        let mut extensions = Extensions::default();
        // Let the synchronous catalog pages finish while the featured cover reply stays pending.
        for _ in 0..4 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| extensions.load(ui.ctx(), &backend));
            output.textures_delta.clear();
        }
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| extensions.load(ui.ctx(), &backend));
        output.textures_delta.clear();
        let delay = output.viewport_output.get(&egui::ViewportId::ROOT).map_or(std::time::Duration::MAX, |v| v.repaint_delay);
        assert!(delay > std::time::Duration::from_secs(1), "waiting for featured covers polled for repaints: {delay:?}");
    }
}
