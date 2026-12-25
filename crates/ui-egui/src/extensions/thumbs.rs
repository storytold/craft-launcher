//! Listing thumbnails for the Extensions page, and the tile that shows one.
//!
//! The catalog names a picture per listing; the backend fetches the ones craft.ing serves itself
//! (`Listing::thumbnail_url`) and keeps them on disk. A listing with no such picture, or whose
//! picture has not arrived, is still being decoded, could not be had or does not decode, shows the
//! launcher's own icon for that app if it is one the launcher installs, and otherwise the icon of
//! its kind, so a tile is never empty.
//!
//! Invariants:
//! - Bytes are checked with `thumbnail_ok` here, so nothing reaches the decoder (which allocates
//!   from the declared size) unchecked.
//! - A picture is decoded and uploaded only once it is drawn in sight, by `decode.rs`: off the UI
//!   thread and scaled down to the size it is drawn at. One that does not decode is drawn as the icon.
//! - The decoded pictures kept never pass `budget` bytes, after any update. Room is found before a
//!   decoding starts (the file's header gives the size) and checked again before its answer is
//!   uploaded. Room comes first from the pictures longest out of sight, which are decoded again
//!   from their bytes when they come back; then from decoding the newcomer smaller; and when the
//!   pictures in sight leave no room, from decoding the largest of them again smaller, one at a time.
//! - An answer from the decoder is taken only by the decoding that asked for it. One for a record
//!   that was let go and made again since is dropped.
//! - Only the listings of the catalog window keep their pictures. When the window changes, the
//!   bytes and the textures of the listings that left are let go; the backend's copy on disk
//!   serves them again without the network.
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::mpsc::TryRecvError;

use artcraft_launcher_core::extensions::{Listing, ThumbnailReply, picture_size, thumbnail_ok};
use artcraft_launcher_core::protocol::Backend;
use egui::Ui;

use super::decode::{Decoded, Decoder, bytes_at};
use crate::theme::Tokens;

/// A thumbnail that was asked for: `None` until it arrives, and for good when it could not be had.
// shortcut: a thumbnail that failed is not asked for again until the launcher restarts. Upgrade
// to a retry when the page gains a refresh action.
type Held = Option<Arc<[u8]>>;

/// How long until the page looks again for thumbnails that are on their way.
const LOOK_AGAIN: std::time::Duration = std::time::Duration::from_millis(100);
/// The largest tile a thumbnail is drawn in, in points. Every tile's picture is decoded for this
/// size, so one listing drawn at two sizes is decoded once.
const TILE: f32 = 64.0;
/// A cover's size is rounded up to this many pixels, so a window being resized does not decode
/// its covers again at every step.
const COVER_STEP: f32 = 128.0;
/// The decoded pictures kept, in bytes of pixels: about 500 tiles at twice the tile's size, or 24
/// covers as wide as a card.
const BUDGET: usize = 32 * 1024 * 1024;

/// The name the uploaded picture fetched from `url` goes by.
fn uri(url: &str) -> String {
    format!("extension-thumbs/{url}")
}

/// The bytes of pixels in a picture's decoded copy, if it has one.
fn pixels(drawn: &Drawn) -> usize {
    drawn.texture.as_ref().map_or(0, |texture| texture.size().iter().product::<usize>() * 4)
}

/// The longest side, in pixels, of a picture's decoded copy, if it has one.
fn longest(drawn: &Drawn) -> usize {
    drawn.texture.as_ref().map_or(0, |texture| texture.size().iter().copied().max().unwrap_or(0))
}

/// A picture that was drawn in sight: decoded, on its way there, or not decodable.
struct Drawn {
    texture: Option<egui::TextureHandle>,
    /// The file's own size in pixels, width then height.
    full: (u32, u32),
    /// The size, in pixels a side, the latest decoding was for.
    side: u32,
    /// The largest size it may be decoded for: lowered when the budget has no room for more.
    // shortcut: a picture made smaller stays so until its record is let go. Upgrade to raising the
    // limit when room comes back, if a blurred cover is ever seen to outlive a crowded view.
    limit: u32,
    /// The number of the latest decoding started for it; an answer with another number is not its own.
    request: u64,
    decoding: bool,
    /// The bytes kept free for the decoding on its way, over what the picture already holds.
    reserved: usize,
    failed: bool,
    /// The frame it was last drawn in sight.
    seen: u64,
}

pub(super) struct Thumbs {
    held: HashMap<String, Held>,
    /// The catalog revision that started the in-flight thumbnail batch, paired with its receiver.
    reply: Option<(u64, ThumbnailReply)>,
    drawn: HashMap<String, Drawn>,
    /// The pictures drawn in sight since the last `sync`, each with the size wanted. The drawing
    /// code only reads the store, so it notes them here for `sync` to act on.
    wanted: RefCell<HashMap<String, u32>>,
    decoder: Decoder,
    frame: u64,
    /// How many decodings were started; each takes the next number.
    requests: u64,
    /// The most bytes of decoded pixels kept.
    budget: usize,
    /// The catalog revision last retained against `held` and `drawn`.
    retained_revision: Option<u64>,
    /// The catalog revision whose missing thumbnails were last requested from the backend.
    requested_revision: Option<u64>,
}

impl Default for Thumbs {
    fn default() -> Self {
        Self {
            held: HashMap::new(),
            reply: None,
            drawn: HashMap::new(),
            wanted: RefCell::default(),
            decoder: Decoder::default(),
            frame: 0,
            requests: 0,
            budget: BUDGET,
            retained_revision: None,
            requested_revision: None,
        }
    }
}

impl Thumbs {
    /// Takes the thumbnails that have arrived, lets go of the pictures `listings` no longer
    /// names, decodes the ones drawn in sight, then asks for those of `listings` not asked for yet.
    ///
    /// `revision` identifies the catalog window: when it matches what was already retained and
    /// requested, `listings` is not scanned again.
    pub(super) fn sync<'a>(&mut self, ctx: &egui::Context, backend: &dyn Backend, revision: u64, listings: impl IntoIterator<Item = &'a Listing>) {
        let mut waiting = false;
        let mut stale_received = false;
        if let Some((reply_revision, reply)) = &self.reply {
            let reply_revision = *reply_revision;
            loop {
                match reply.try_recv() {
                    Ok((url, result)) => {
                        self.held.insert(url, result.ok().filter(|bytes| thumbnail_ok(bytes)).map(Arc::from));
                        if reply_revision != revision {
                            stale_received = true;
                        }
                        ctx.request_repaint();
                    }
                    Err(TryRecvError::Empty) => {
                        waiting = true;
                        break;
                    }
                    Err(TryRecvError::Disconnected) => {
                        self.reply = None;
                        break;
                    }
                }
            }
        }
        let need_retain = self.retained_revision != Some(revision) || stale_received;
        let need_request = !waiting && self.requested_revision != Some(revision);
        if !need_retain && !need_request {
            self.decode(ctx);
            if waiting {
                ctx.request_repaint_after(LOOK_AGAIN);
            }
            return;
        }
        // One pass: `listings` can be read only once.
        let mut icons = HashSet::new();
        let mut named = HashSet::new();
        for listing in listings {
            if let Some(icon) = listing.thumbnail_url() {
                if need_request {
                    icons.insert(icon.clone());
                }
                named.insert(icon);
            }
            named.extend(listing.cover_url());
        }
        if need_retain {
            // A record with no picture (on its way, or failed) is only its address, and stays so
            // that nothing is asked for twice.
            self.held.retain(|url, held| held.is_none() || named.contains(url));
            self.drawn.retain(|url, _| named.contains(url));
            self.retained_revision = Some(revision);
        }
        self.decode(ctx);
        if waiting {
            ctx.request_repaint_after(LOOK_AGAIN);
            return;
        }
        if need_request {
            self.requested_revision = Some(revision);
            let mut wanted: Vec<String> = named.into_iter().filter(|url| !self.held.contains_key(url)).collect();
            wanted.sort_unstable();
            // The small icons first; the covers are far larger.
            wanted.sort_by_key(|url| !icons.contains(url));
            if wanted.is_empty() {
                return;
            }
            self.held.extend(wanted.iter().map(|url| (url.clone(), None)));
            self.reply = backend.extension_thumbnails(wanted).map(|reply| (revision, reply));
            // The workers only send: without this an idle page would not look until its next frame.
            if self.reply.is_some() {
                ctx.request_repaint_after(LOOK_AGAIN);
            }
        }
    }

    /// Notes the pictures drawn in sight since the last call, uploads the ones the decoder has
    /// finished and starts on the ones still to decode, each only when the budget has room for it.
    fn decode(&mut self, ctx: &egui::Context) {
        self.frame += 1;
        let mut wanted: Vec<(String, u32)> = self.wanted.borrow_mut().drain().collect();
        // In a fixed order, so the same view gives the same pictures their room.
        wanted.sort_unstable();
        for (url, _) in &wanted {
            if let Some(drawn) = self.drawn.get_mut(url) {
                drawn.seen = self.frame;
            }
        }
        for done in self.decoder.take() {
            self.admit(ctx, done);
        }
        let mut crowded = Vec::new();
        for (url, side) in wanted {
            let Some(Some(bytes)) = self.held.get(&url) else { continue };
            let bytes = bytes.clone();
            let frame = self.frame;
            let drawn = self.drawn.entry(url.clone()).or_insert_with(|| Drawn {
                texture: None,
                // The bytes were checked when they arrived, so they name a size.
                full: picture_size(&bytes).unwrap_or((side, side)),
                side: 0,
                limit: u32::MAX,
                request: 0,
                decoding: false,
                reserved: 0,
                failed: false,
                seen: frame,
            });
            let (full, have, limit, held) = (drawn.full, drawn.side, drawn.limit, pixels(drawn));
            let want = side.min(limit);
            // Not started here while the decoder is busy: the picture is noted again by the next
            // frame that draws it, and the decoder asks for that frame when it has finished one.
            if drawn.failed || drawn.decoding || !(have < want || have > limit) || !self.decoder.free() {
                continue;
            }
            // A picture being made smaller takes no more room than it holds. Another is tried at
            // half the size while it has no room, but a picture with nothing to show yet is not
            // made smaller than half the largest in sight: that one gives way first. A picture
            // wanted smaller than that half is tried at the size wanted.
            let least = if have > limit {
                want
            } else if held > 0 {
                have.saturating_add(1)
            } else {
                (self.largest_in_sight(&url) / 2).clamp(1, want.max(1))
            };
            let mut fits = None;
            let mut size = want;
            while size >= least && fits.is_none() {
                let more = bytes_at(full, size).saturating_sub(held);
                if self.make_room(&url, more) {
                    fits = Some((size, more));
                }
                size /= 2;
            }
            let Some(drawn) = self.drawn.get_mut(&url) else { continue };
            match fits {
                Some((size, more)) => {
                    self.requests += 1;
                    drawn.request = self.requests;
                    drawn.decoding = true;
                    drawn.reserved = more;
                    drawn.side = size;
                    // Only a size the budget forced is a limit: one that fits as wanted may grow later.
                    if size < want {
                        drawn.limit = size;
                    }
                    self.decoder.start(ctx, url, drawn.request, bytes, size);
                }
                // It stays as sharp as it is.
                None if held > 0 => drawn.limit = have,
                None => crowded.push(url),
            }
        }
        if !crowded.is_empty() {
            self.shrink(ctx, &crowded);
        }
    }

    /// Takes an answer from the decoder: uploaded when it is the picture's latest decoding and
    /// the budget has room for it. One for a picture let go while it was decoding, or made again
    /// since with a later decoding of its own, is dropped.
    fn admit(&mut self, ctx: &egui::Context, done: Decoded) {
        let Some(drawn) = self.drawn.get_mut(&done.url).filter(|drawn| drawn.request == done.request) else { return };
        drawn.decoding = false;
        drawn.reserved = 0;
        let held = pixels(drawn);
        let Some(image) = done.image else {
            // A picture decoded before stays as it is; one never decoded shows the icon for good.
            drawn.failed = drawn.texture.is_none();
            ctx.request_repaint();
            return;
        };
        let side = u32::try_from(image.size.iter().copied().max().unwrap_or(0)).unwrap_or(u32::MAX);
        let fits = self.make_room(&done.url, (image.size.iter().product::<usize>() * 4).saturating_sub(held));
        let Some(drawn) = self.drawn.get_mut(&done.url) else { return };
        if fits {
            drawn.texture = Some(ctx.load_texture(uri(&done.url), image, egui::TextureOptions::LINEAR));
        } else if held > 0 {
            // No room after all: the picture stays as sharp as it is.
            drawn.limit = u32::try_from(longest(drawn)).unwrap_or(u32::MAX);
            drawn.side = drawn.limit;
        } else if side > 1 {
            // No room after all: decoded again at half the size.
            drawn.limit = side / 2;
            drawn.side = 0;
        } else {
            drawn.failed = true;
        }
        ctx.request_repaint();
    }

    /// Whether `more` bytes can be kept within the budget, beside what is kept and what is kept
    /// free for the decodings on their way. Pictures out of sight are let go for it, the one
    /// longest out of sight first; never the picture at `url`, nor one drawn this frame.
    fn make_room(&mut self, url: &str, more: usize) -> bool {
        loop {
            let taken = self.drawn.values().map(|drawn| pixels(drawn) + drawn.reserved).sum::<usize>();
            if taken.saturating_add(more) <= self.budget {
                return true;
            }
            let oldest = self
                .drawn
                .iter()
                .filter(|(other, drawn)| drawn.seen < self.frame && drawn.texture.is_some() && other.as_str() != url)
                .min_by_key(|(_, drawn)| drawn.seen);
            let Some(oldest) = oldest.map(|(url, _)| url.clone()) else { return false };
            self.drawn.remove(&oldest);
        }
    }

    /// The longest side, in pixels, of the largest decoded picture in sight other than `url`'s.
    fn largest_in_sight(&self, url: &str) -> u32 {
        let longest =
            self.drawn.iter().filter(|(other, drawn)| drawn.seen == self.frame && other.as_str() != url).map(|(_, drawn)| longest(drawn)).max();
        u32::try_from(longest.unwrap_or(0)).unwrap_or(u32::MAX)
    }

    /// Has the largest picture in sight decoded again at half its size, because the `crowded`
    /// pictures in sight have no room. It stays drawn as it is until the smaller one is ready.
    /// One at a time: nothing is made smaller while a decoding is still to start or to answer,
    /// so no picture loses more than the budget asks for. With nothing left to make smaller, the
    /// crowded pictures show their icons.
    fn shrink(&mut self, ctx: &egui::Context, crowded: &[String]) {
        if self.drawn.values().any(|drawn| drawn.decoding || drawn.side > drawn.limit) {
            return;
        }
        let frame = self.frame;
        let largest = self.drawn.values_mut().filter(|drawn| drawn.seen == frame && longest(drawn) > 1).max_by_key(|drawn| pixels(drawn));
        if let Some(drawn) = largest {
            drawn.limit = u32::try_from(longest(drawn) / 2).unwrap_or(u32::MAX);
            // The picture is decoded for a size no smaller than its own, so this is past the limit.
            drawn.side = drawn.side.max(drawn.limit.saturating_add(1));
            ctx.request_repaint();
            return;
        }
        for url in crowded {
            if let Some(drawn) = self.drawn.get_mut(url) {
                drawn.failed = true;
            }
        }
    }

    /// Drops decoded textures bound to a destroyed `egui::Context` while keeping downloaded bytes so
    /// the next window re-uploads them without fetching again.
    pub(super) fn detach_context(&mut self) {
        self.drawn.clear();
        self.wanted.borrow_mut().clear();
        self.frame = 0;
    }

    #[cfg(test)]
    pub(super) fn seed_context_state_for_test(&mut self, ctx: &egui::Context) {
        let texture = ctx.load_texture("extension-thumbs/test", egui::ColorImage::example(), egui::TextureOptions::LINEAR);
        self.drawn.insert(
            "https://craft.ing/test.png".into(),
            Drawn { texture: Some(texture), full: (2, 2), side: 2, limit: 2, request: 1, decoding: false, reserved: 0, failed: false, seen: 1 },
        );
        self.frame = 5;
    }

    #[cfg(test)]
    pub(super) fn has_context_state_for_test(&self) -> bool {
        !self.drawn.is_empty() || self.frame > 0
    }

    /// The bytes of pixels in the decoded pictures kept.
    #[cfg(test)]
    pub(super) fn kept(&self) -> usize {
        self.drawn.values().map(pixels).sum()
    }

    /// The decoded picture fetched from `url`, for drawing `points` a side. `None` until it has
    /// arrived and been decoded, and for one that does not decode, so that the caller draws the
    /// listing's icon in its place. A picture `in_sight` is noted, so that `sync` decodes it and
    /// keeps it; one out of sight is neither decoded nor kept for this call.
    fn texture(&self, ctx: &egui::Context, url: Option<String>, points: f32, in_sight: bool) -> Option<&egui::TextureHandle> {
        let url = url?;
        self.held.get(&url)?.as_ref()?;
        let drawn = self.drawn.get(&url);
        if in_sight {
            let side = (points * ctx.pixels_per_point()).ceil().max(1.0) as u32;
            // Not yet decoded for this size: `sync` starts on it in the next frame. While the
            // decoder is busy no frame is asked for: it asks for one when it has finished a picture.
            if self.decoder.free() && drawn.is_none_or(|drawn| !drawn.failed && !drawn.decoding && drawn.side < side.min(drawn.limit)) {
                ctx.request_repaint();
            }
            let mut wanted = self.wanted.borrow_mut();
            let noted = wanted.entry(url).or_insert(side);
            *noted = (*noted).max(side);
        }
        drawn?.texture.as_ref()
    }

    /// A listing's picture for a dialog's header: its thumbnail, or the launcher's own icon when
    /// the listing is an app the launcher installs.
    pub(super) fn picture(&self, ctx: &egui::Context, item: &Listing) -> Option<egui::ImageSource<'static>> {
        let thumbnail = (!self.held.is_empty())
            .then(|| self.texture(ctx, item.thumbnail_url(), TILE, true))
            .flatten()
            .map(|texture| egui::load::SizedTexture::from_handle(texture).into());
        thumbnail.or_else(|| crate::icons::app(super::parts::craft_app(item)?))
    }

    /// Whether the listing's thumbnail is drawn, taking it as in sight: `None` while it is still
    /// to be decoded.
    #[cfg(test)]
    pub(super) fn drawn(&self, ctx: &egui::Context, item: &Listing) -> Option<bool> {
        let Some(url) = item.thumbnail_url() else { return Some(false) };
        if self.texture(ctx, Some(url.clone()), TILE, true).is_some() {
            return Some(true);
        }
        match (self.held.get(&url), self.drawn.get(&url)) {
            (Some(Some(_)), drawn) if drawn.is_none_or(|drawn| !drawn.failed) => None,
            _ => Some(false),
        }
    }

    /// Hands in `image` as the answer of a decoding of the listing's thumbnail that was started
    /// for a record since let go.
    #[cfg(test)]
    pub(super) fn answer_late(&self, item: &Listing, image: egui::ColorImage) {
        let Some(url) = item.thumbnail_url() else { return };
        self.decoder.answer(Decoded { url, request: 0, image: Some(image) });
    }

    /// A store that keeps at most `budget` bytes of decoded pictures.
    #[cfg(test)]
    pub(super) fn with_budget(budget: usize) -> Self {
        Self { budget, ..Self::default() }
    }

    /// How many pictures were started on: decoded, being decoded, or found not to decode.
    #[cfg(test)]
    pub(super) fn started(&self) -> usize {
        self.drawn.len()
    }

    /// The size, in pixels, of the listing's decoded thumbnail.
    #[cfg(test)]
    pub(super) fn decoded_size(&self, item: &Listing) -> Option<[usize; 2]> {
        self.drawn.get(&item.thumbnail_url()?)?.texture.as_ref().map(egui::TextureHandle::size)
    }

    /// A listing's tile, `size` square: its thumbnail, or the icon of its kind on the tile's
    /// surface. The tile is decoration; the listing's name beside it is what a screen reader reads.
    pub(super) fn tile(&self, ui: &mut Ui, item: &Listing, size: f32, t: &Tokens) {
        let (tile, _) = ui.allocate_exact_size(egui::Vec2::splat(size), egui::Sense::hover());
        if !self.held.is_empty()
            && let Some(picture) = self.texture(ui.ctx(), item.thumbnail_url(), TILE, ui.is_rect_visible(tile))
        {
            egui::Image::new(egui::load::SizedTexture::from_handle(picture)).paint_at(ui, tile);
            return;
        }
        // A listing for an app the launcher installs shows the icon the launcher already has.
        if let Some(icon) = super::parts::craft_app(item).and_then(|app| crate::icons::app_image(ui.ctx(), app, true)) {
            icon.paint_at(ui, tile);
            return;
        }
        ui.painter().rect_filled(tile, 0.0, t.context_surface);
        if let Some(icon) = crate::icons::glyph(super::parts::kind_glyph(&item.details.kind)) {
            let glyph = egui::Rect::from_center_size(tile.center(), egui::Vec2::splat((size * 0.5).round()));
            egui::Image::new(icon).tint(t.accent_ink).paint_at(ui, glyph);
        }
    }

    /// A listing's cover as a texture, once it has arrived and is decoded, for a caller that
    /// paints it itself (the stage turns it). `size` is the size it will be shown at, rounded as
    /// `cover` rounds it, so a listing on the stage and in a rail is decoded once. A cover
    /// `in_sight` is noted for `sync` to decode and keep, within the budget.
    pub(super) fn cover_texture(&self, ui: &Ui, item: &Listing, size: egui::Vec2, in_sight: bool) -> Option<egui::load::SizedTexture> {
        if self.held.is_empty() {
            return None;
        }
        let points = (size.x.max(size.y) / COVER_STEP).ceil() * COVER_STEP;
        self.texture(ui.ctx(), item.cover_url(), points, in_sight).map(egui::load::SizedTexture::from_handle)
    }

    /// A listing's cover inside `rect`, whole and in its own proportions, on the tile's surface:
    /// the one craft.ing names. Until it arrives and is decoded, and when the listing has none or
    /// it does not decode, the listing's tile stands in.
    pub(super) fn cover(&self, ui: &mut Ui, item: &Listing, rect: egui::Rect, t: &Tokens) {
        ui.painter().rect_filled(rect, 0.0, t.context_surface);
        let points = (rect.width().max(rect.height()) / COVER_STEP).ceil() * COVER_STEP;
        let picture = (!self.held.is_empty()).then(|| self.texture(ui.ctx(), item.cover_url(), points, ui.is_rect_visible(rect))).flatten();
        let Some(picture) = picture else {
            let tile = egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(64.0_f32.min(rect.height())));
            ui.scope_builder(egui::UiBuilder::new().max_rect(tile), |ui| self.tile(ui, item, tile.width(), t));
            return;
        };
        let size = picture.size_vec2();
        let fit = (rect.width() / size.x).min(rect.height() / size.y);
        egui::Image::new(egui::load::SizedTexture::from_handle(picture)).paint_at(ui, egui::Rect::from_center_size(rect.center(), size * fit));
    }
}
