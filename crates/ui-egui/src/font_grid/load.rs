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
use craft_font_manager::craft_font_catalog::{FaceInfo, FontFileError, read_single_face};
use craft_font_manager::index::Index;
use craft_font_manager::store::Installer;

use super::LibraryFamily;

/// A running read of the indexes: its one result arrives here.
pub(super) type IndexJob = mpsc::Receiver<Result<Index, String>>;

/// The largest installed face drawn as a card or row preview: every registered face stays in memory.
pub(super) const MAX_INSTALLED_PREVIEW_BYTES: u64 = 4 * 1024 * 1024;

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
    pub(super) face: Option<egui::FontData>,
}

/// Single-worker bounded loader for installed font preview faces, keeping disk reads off the UI thread.
pub(super) struct InstalledLoader {
    tx: mpsc::SyncSender<InstalledRequest>,
    rx: mpsc::Receiver<InstalledPreview>,
}

/// The installed `family`'s Regular as a font of its own, or the nearest style whose face is within
/// [`MAX_INSTALLED_PREVIEW_BYTES`] and can be read. `None` when no style is.
pub(super) fn load_installed_preview(catalog: &Catalog, family: &str) -> Option<egui::FontData> {
    let regular = catalog.resolve(family, "Regular").map(|(face, _)| face);
    let mut others = catalog.styles(family);
    let from_regular = |face: &FaceInfo| (face.weight - 400.0).abs();
    others.sort_by(|a, b| a.italic.cmp(&b.italic).then(from_regular(a).total_cmp(&from_regular(b))));
    regular.into_iter().chain(others).find_map(|face| preview_face(catalog, &face))
}

/// `face` as a font of its own. Only that face is read, and only its size counts, so a large
/// collection costs what one of its faces does. `None` when it is over the limit or can't be read.
fn preview_face(catalog: &Catalog, face: &FaceInfo) -> Option<egui::FontData> {
    // Refuses a face over the limit before it reads any of its tables.
    let alone = face.path.as_deref().map(|path| read_single_face(path, face.index, MAX_INSTALLED_PREVIEW_BYTES));
    let mut data = match alone {
        Some(Ok(bytes)) => egui::FontData::from_owned(bytes),
        // Not in a plain font file: in a Mac suitcase, or added as bytes. Or the file was damaged since
        // the scan, and egui panics on a font that it can't parse.
        None | Some(Err(FontFileError::NotAFont)) => {
            let loaded = catalog.load(face).ok().filter(|loaded| loaded.bytes.len() as u64 <= MAX_INSTALLED_PREVIEW_BYTES)?;
            skrifa::FontRef::from_index(&loaded.bytes, loaded.index).ok()?;
            let mut data = egui::FontData::from_owned(loaded.bytes.to_vec());
            data.index = loaded.index;
            data
        }
        Some(Err(_)) => return None,
    };
    // Regular can be a named setting of a variable font whose own default is another weight.
    data.tweak.coords = egui::epaint::text::VariationCoords::new(face.variations.iter().map(|(tag, value)| (tag, *value)));
    Some(data)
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
                    if res_tx.send(InstalledPreview { key: req.key, face }).is_err() {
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
