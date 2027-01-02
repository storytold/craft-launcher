//! Reads the font indexes and installed preview faces for the Fonts grid on background threads.
//!
//! Reading and parsing the indexes takes long enough to freeze a frame (about half a second on a
//! fast desktop), and reading installed font files from disk can stall scrolling, so the page
//! leaves both off the UI thread whenever a worker thread can be started.
//!
//! Invariants: every [`start`] ends in exactly one result on its channel and calls `on_ready`
//! after sending and closing its sender when running on a worker thread, so the window wakes
//! without polling.

use std::sync::{Arc, mpsc};

use craft_font_manager::Catalog;
use craft_font_manager::index::Index;
use craft_font_manager::store::Installer;

use super::LibraryFamily;

/// A running read of the indexes: its one result arrives here.
pub(super) type IndexJob = mpsc::Receiver<Result<Index, String>>;

/// The largest installed font file loaded whole as a card or row preview.
pub(super) const MAX_INSTALLED_PREVIEW_BYTES: usize = 4 * 1024 * 1024;

/// Maximum in-flight installed-font preview requests; fast scrolling leaves off-screen cards
/// unqueued instead of piling up background disk reads.
const INSTALLED_PREVIEW_QUEUE: usize = 32;

struct InstalledRequest {
    catalog: Arc<Catalog>,
    key: String,
    family: String,
}

/// One completed background load of an installed font's preview face.
pub(super) struct InstalledPreview {
    pub(super) key: String,
    pub(super) family: String,
    /// `None` when the family has no readable file within [`MAX_INSTALLED_PREVIEW_BYTES`].
    pub(super) face: Option<(Vec<u8>, u32)>,
}

/// Single-worker bounded loader for installed font preview faces, keeping disk reads off the UI thread.
pub(super) struct InstalledLoader {
    tx: mpsc::SyncSender<InstalledRequest>,
    rx: mpsc::Receiver<InstalledPreview>,
}

/// Reads the first usable face of installed `family` within [`MAX_INSTALLED_PREVIEW_BYTES`],
/// skipping files already known to exceed the limit without reading them from disk.
pub(super) fn load_installed_preview(catalog: &Catalog, family: &str) -> Option<(Vec<u8>, u32)> {
    let name = catalog.family(family)?;
    for face in catalog.styles(&name) {
        if face.file_bytes.is_some_and(|bytes| bytes > MAX_INSTALLED_PREVIEW_BYTES as u64) {
            continue;
        }
        if let Ok(data) = catalog.load(&face)
            && data.bytes.len() <= MAX_INSTALLED_PREVIEW_BYTES
        {
            return Some((data.bytes.to_vec(), data.index));
        }
    }
    None
}

impl InstalledLoader {
    pub(super) fn start(ctx: egui::Context) -> Option<Self> {
        let (req_tx, req_rx) = mpsc::sync_channel::<InstalledRequest>(INSTALLED_PREVIEW_QUEUE);
        // Bound completed faces too. A hidden page stops draining results.
        let (res_tx, res_rx) = mpsc::sync_channel(4);
        std::thread::Builder::new()
            .name("font-installed-preview".into())
            .spawn(move || {
                while let Ok(req) = req_rx.recv() {
                    let face = load_installed_preview(&req.catalog, &req.family);
                    if res_tx.send(InstalledPreview { key: req.key, family: req.family, face }).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            })
            .ok()?;
        Some(Self { tx: req_tx, rx: res_rx })
    }

    /// Enqueues a preview load without blocking. Returns `Err` when the queue is full (so a card
    /// that stays visible can retry on a later pass) or the worker disconnected.
    pub(super) fn request(&self, catalog: &Arc<Catalog>, key: String, family: String) -> Result<(), mpsc::TrySendError<()>> {
        self.tx.try_send(InstalledRequest { catalog: Arc::clone(catalog), key, family }).map_err(|err| match err {
            mpsc::TrySendError::Full(_) => mpsc::TrySendError::Full(()),
            mpsc::TrySendError::Disconnected(_) => mpsc::TrySendError::Disconnected(()),
        })
    }

    pub(super) fn try_recv(&self) -> Result<InstalledPreview, mpsc::TryRecvError> {
        self.rx.try_recv()
    }
}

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
