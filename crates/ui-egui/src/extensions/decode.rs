//! Decoding of the Extensions page's pictures, to the size they are drawn at and off the UI thread.
//!
//! A catalog picture can be far larger than its tile (up to `MAX_THUMBNAIL_SIDE` a side), and a
//! decoded picture is four bytes a pixel. So a picture is decoded on a worker, scaled down there to
//! the size asked for, and only the scaled copy comes back to be uploaded.
//!
//! Invariants:
//! - The caller has checked the bytes with `thumbnail_ok`, so the decoder allocates within that
//!   limit. The full-size copy lives only inside the worker.
//! - Every picture started is answered once, also when it does not decode or no worker could start.
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

/// How many pictures are decoded at one time. Each holds a full-size copy while it works.
const AT_ONCE: usize = 2;

/// A picture a worker has finished with: `image` is `None` when the bytes do not decode.
pub(super) struct Decoded {
    pub(super) url: String,
    /// The number the caller gave this decoding, so an answer that comes after a later one for
    /// the same picture can be told apart.
    pub(super) request: u64,
    pub(super) image: Option<egui::ColorImage>,
}

/// `bytes` decoded and scaled down, in its own proportions, to fit a square of `side` pixels. A
/// picture that already fits is kept as it is. `None` when the bytes do not decode.
pub(super) fn scaled(bytes: &[u8], side: u32) -> Option<egui::ColorImage> {
    let picture = image::load_from_memory(bytes).ok()?;
    let picture = if picture.width() > side || picture.height() > side { picture.thumbnail(side, side) } else { picture };
    let rgba = picture.to_rgba8();
    let size = [usize::try_from(rgba.width()).ok()?, usize::try_from(rgba.height()).ok()?];
    (size[0] > 0 && size[1] > 0).then(|| egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}

/// The most bytes of pixels [`scaled`] gives for a picture of `full` pixels (width, height)
/// fitted to `side`: never less than the real figure, so room kept for it is enough.
pub(super) fn bytes_at(full: (u32, u32), side: u32) -> usize {
    let (width, height) = (u64::from(full.0), u64::from(full.1));
    let (longest, side) = (width.max(height), u64::from(side));
    // Rounded up; the scaling itself rounds to the nearest pixel.
    let fitted = |length: u64| if longest > side { (length * side).div_ceil(longest).max(1) } else { length };
    usize::try_from(fitted(width) * fitted(height) * 4).unwrap_or(usize::MAX)
}

pub(super) struct Decoder {
    tx: Sender<Decoded>,
    rx: Receiver<Decoded>,
    running: usize,
}

impl Default for Decoder {
    fn default() -> Self {
        let (tx, rx) = channel();
        Self { tx, rx, running: 0 }
    }
}

impl Decoder {
    /// Whether another picture may be started now.
    pub(super) fn free(&self) -> bool {
        self.running < AT_ONCE
    }

    /// Decodes `bytes` to fit `side` pixels. The answer comes through [`Self::take`] with
    /// `request` on it, and a frame is asked for when it is there.
    pub(super) fn start(&mut self, ctx: &egui::Context, url: String, request: u64, bytes: Arc<[u8]>, side: u32) {
        self.running += 1;
        let (tx, repaint) = (self.tx.clone(), ctx.clone());
        let work = {
            let url = url.clone();
            move || {
                // The page may have gone: then nobody is left to take the answer.
                let _ = tx.send(Decoded { url, request, image: scaled(&bytes, side) });
                repaint.request_repaint();
            }
        };
        #[cfg(not(target_arch = "wasm32"))]
        if std::thread::Builder::new().name("extension-picture".into()).spawn(work).is_err() {
            // No worker could start: the picture is answered as one that cannot be shown.
            let _ = self.tx.send(Decoded { url, request, image: None });
            ctx.request_repaint();
        }
        // The browser has no worker threads here, and the web build draws no Extensions page.
        #[cfg(target_arch = "wasm32")]
        {
            let _ = url;
            work();
        }
    }

    /// Hands in an answer as a worker would, for a decoding that was never started here.
    #[cfg(test)]
    pub(super) fn answer(&self, decoded: Decoded) {
        let _ = self.tx.send(decoded);
    }

    /// The pictures finished since the last call.
    pub(super) fn take(&mut self) -> Vec<Decoded> {
        let done: Vec<Decoded> = self.rx.try_iter().collect();
        self.running = self.running.saturating_sub(done.len());
        done
    }
}
