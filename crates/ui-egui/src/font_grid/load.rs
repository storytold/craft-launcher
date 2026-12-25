//! Reads the font indexes for the Fonts grid on a thread of its own.
//!
//! Reading and parsing the indexes takes long enough to freeze a frame (about half a second on a
//! fast desktop), so the page never does it on the UI thread while a thread can be started.
//!
//! Invariants: every [`start`] ends in exactly one result on its channel and calls `on_ready`
//! after sending and closing its sender when running on a worker thread, so the window wakes
//! without polling.

use std::sync::{Arc, mpsc};

use craft_font_manager::index::Index;
use craft_font_manager::store::Installer;

use super::LibraryFamily;

/// A running read of the indexes: its one result arrives here.
pub(super) type IndexJob = mpsc::Receiver<Result<Index, String>>;

/// The store's indexes, read on the calling thread.
pub(super) fn read(store: &Arc<dyn Installer>) -> Result<Index, String> {
    store.indexes().map_err(|e| e.to_string())
}

/// Starts reading the store's indexes on a thread. When the worker finishes, it drops its sender
/// and calls `on_ready` to wake the window. Where no thread can be started, the read happens here
/// before this returns, as it did before the page had a thread for it.
pub(super) fn start(store: &Arc<dyn Installer>, on_ready: impl Fn() + Send + 'static) -> IndexJob {
    let (tx, rx) = mpsc::channel();
    let (reader, sender) = (Arc::clone(store), tx.clone());
    let spawned = std::thread::Builder::new().name("font-index-read".into()).spawn(move || {
        artcraft_launcher_core::protocol::run_reply_worker(sender, on_ready, |sender| {
            let _ = sender.send(read(&reader));
        });
    });
    if spawned.is_err() {
        let _ = tx.send(read(store));
    }
    rx
}

/// The grid's rows for the families of `index`, none marked installed yet.
pub(super) fn families(index: &Index) -> Vec<LibraryFamily> {
    index
        .families()
        .iter()
        .map(|f| LibraryFamily {
            family: f.family.clone(),
            source_id: f.source.clone(),
            script: String::new(),
            category: f.categories.first().map(|s| s.replace('_', " ").to_lowercase()).unwrap_or_default(),
            styles_count: f.files.len(),
            variable: f.files.iter().any(|file| !file.axes.is_empty()),
            source: craft_font_manager::index::source_label(index, f).0.to_owned(),
            installed: false,
            favourite: false,
        })
        .collect()
}
