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
//! - The decoded pictures kept are capped at `budget` bytes. Past that, the ones longest out of
//!   sight are let go first; they are decoded again from their bytes when they come back. When the
//!   pictures in sight alone are past it, the largest are decoded again smaller, one at a time.
//! - An answer from the decoder is taken only by the decoding that asked for it. One for a record
//!   that was let go and made again since is dropped.
//! - Only the listings of the catalog window keep their pictures. When the window changes, the
//!   bytes and the textures of the listings that left are let go; the backend's copy on disk
//!   serves them again without the network.
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::mpsc::TryRecvError;

use artcraft_launcher_core::extensions::{Listing, ThumbnailReply, thumbnail_ok};
use artcraft_launcher_core::protocol::Backend;
use egui::Ui;

use super::decode::Decoder;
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

/// A picture that was drawn in sight: decoded, on its way there, or not decodable.
struct Drawn {
    texture: Option<egui::TextureHandle>,
    /// The size, in pixels a side, the latest decoding was for.
    side: u32,
    /// The largest size it may be decoded for: lowered when the pictures in sight are past the budget.
    // shortcut: a picture made smaller stays so until its record is let go. Upgrade to raising the
    // limit when room comes back, if a blurred cover is ever seen to outlive a crowded view.
    limit: u32,
    /// The number of the latest decoding started for it; an answer with another number is not its own.
    request: u64,
    decoding: bool,
    failed: bool,
    /// The frame it was last drawn in sight.
    seen: u64,
}

pub(super) struct Thumbs {
    held: HashMap<String, Held>,
    reply: Option<ThumbnailReply>,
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
    /// The screenshots that stand in for the covers of Craft app listings.
    pub(super) apps: super::app_shots::AppShots,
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
            apps: super::app_shots::AppShots::default(),
        }
    }
}

impl Thumbs {
    /// Takes the thumbnails that have arrived, lets go of the pictures `listings` no longer
    /// names, decodes the ones drawn in sight, then asks for those of `listings` not asked for yet.
    pub(super) fn sync(&mut self, ctx: &egui::Context, backend: &dyn Backend, listings: &[Listing]) {
        let mut waiting = false;
        if let Some(reply) = &self.reply {
            loop {
                match reply.try_recv() {
                    Ok((url, result)) => {
                        self.held.insert(url, result.ok().filter(|bytes| thumbnail_ok(bytes)).map(Arc::from));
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
        let named: HashSet<String> = listings.iter().flat_map(|listing| [listing.thumbnail_url(), listing.cover_url()]).flatten().collect();
        // A record with no picture (on its way, or failed) is only its address, and stays so that
        // nothing is asked for twice.
        self.held.retain(|url, held| held.is_none() || named.contains(url));
        self.drawn.retain(|url, _| named.contains(url));
        self.decode(ctx);
        if waiting {
            ctx.request_repaint_after(LOOK_AGAIN);
            return;
        }
        let mut wanted: Vec<String> = named.into_iter().filter(|url| !self.held.contains_key(url)).collect();
        wanted.sort_unstable();
        // The small icons first; the covers are far larger.
        wanted.sort_by_key(|url| url.contains("/project-images/"));
        if wanted.is_empty() {
            return;
        }
        self.held.extend(wanted.iter().map(|url| (url.clone(), None)));
        self.reply = backend.extension_thumbnails(wanted);
        // The workers only send: without this an idle page would not look until its next frame.
        if self.reply.is_some() {
            ctx.request_repaint_after(LOOK_AGAIN);
        }
    }

    /// Uploads the pictures the decoder has finished, starts on the ones drawn in sight since the
    /// last call, and lets go of pictures out of sight while more than the budget is kept. When
    /// the pictures in sight alone are more than the budget, the largest is decoded again smaller.
    fn decode(&mut self, ctx: &egui::Context) {
        self.frame += 1;
        for done in self.decoder.take() {
            // A picture let go while it was decoding has no record, or a new one with a later
            // decoding of its own: the answer is dropped.
            let Some(drawn) = self.drawn.get_mut(&done.url).filter(|drawn| drawn.request == done.request) else { continue };
            drawn.decoding = false;
            match done.image {
                Some(image) => drawn.texture = Some(ctx.load_texture(uri(&done.url), image, egui::TextureOptions::LINEAR)),
                // A picture decoded before stays as it is; one never decoded shows the icon for good.
                None => drawn.failed = drawn.texture.is_none(),
            }
            ctx.request_repaint();
        }
        for (url, side) in self.wanted.take() {
            let Some(Some(bytes)) = self.held.get(&url) else { continue };
            let drawn = self.drawn.entry(url.clone()).or_insert(Drawn {
                texture: None,
                side: 0,
                limit: u32::MAX,
                request: 0,
                decoding: false,
                failed: false,
                seen: 0,
            });
            drawn.seen = self.frame;
            let side = side.min(drawn.limit);
            // Not started here while the decoder is busy: the picture is noted again by the next
            // frame that draws it, and the decoder asks for that frame when it has finished one.
            if !drawn.failed && !drawn.decoding && (drawn.side < side || drawn.side > drawn.limit) && self.decoder.free() {
                self.requests += 1;
                drawn.request = self.requests;
                drawn.decoding = true;
                drawn.side = side;
                self.decoder.start(ctx, url, drawn.request, bytes.clone(), side);
            }
        }
        let mut kept = self.kept();
        while kept > self.budget {
            // A picture drawn this frame is never let go: it would only be decoded again at once.
            let oldest =
                self.drawn.iter().filter(|(_, drawn)| drawn.seen < self.frame && drawn.texture.is_some()).min_by_key(|(_, drawn)| drawn.seen);
            let Some(url) = oldest.map(|(url, _)| url.clone()) else { break };
            self.drawn.remove(&url);
            kept = self.kept();
        }
        if kept > self.budget {
            self.shrink(ctx);
        }
    }

    /// Has the largest picture kept decoded again at half its size, because the pictures in
    /// sight are more than the budget. It stays drawn as it is until the smaller one is ready.
    /// One at a time: nothing is made smaller while a decoding is still to start or to answer,
    /// so no picture loses more than the budget asks for.
    fn shrink(&mut self, ctx: &egui::Context) {
        if self.drawn.values().any(|drawn| drawn.decoding || drawn.side > drawn.limit) {
            return;
        }
        let longest = |drawn: &Drawn| drawn.texture.as_ref().map_or(0, |texture| texture.size().iter().copied().max().unwrap_or(0));
        let largest = self.drawn.values_mut().filter(|drawn| longest(drawn) > 1).max_by_key(|drawn| pixels(drawn));
        if let Some(drawn) = largest {
            drawn.limit = u32::try_from(longest(drawn) / 2).unwrap_or(u32::MAX);
            // The picture is decoded for a size no smaller than its own, so this is past the limit.
            drawn.side = drawn.side.max(drawn.limit.saturating_add(1));
            ctx.request_repaint();
        }
    }

    /// The bytes of pixels in the decoded pictures kept.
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
            // Not yet decoded for this size: `sync` starts on it in the next frame.
            if drawn.is_none_or(|drawn| !drawn.failed && !drawn.decoding && drawn.side < side.min(drawn.limit)) {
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
        let thumbnail = self.texture(ctx, item.thumbnail_url(), TILE, true).map(|texture| egui::load::SizedTexture::from_handle(texture).into());
        thumbnail.or_else(|| crate::icons::app(&item.path_slug))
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
        self.decoder.answer(super::decode::Decoded { url, request: 0, image: Some(image) });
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
        if let Some(picture) = self.texture(ui.ctx(), item.thumbnail_url(), TILE, ui.is_rect_visible(tile)) {
            egui::Image::new(egui::load::SizedTexture::from_handle(picture)).paint_at(ui, tile);
            return;
        }
        // A listing for an app the launcher installs shows the icon the launcher already has.
        if let Some(icon) = crate::icons::app_image(ui.ctx(), &item.path_slug, true) {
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
    /// `in_sight` is noted for `sync` to decode and keep, within the budget. Without a cover of
    /// its own, a Craft app listing gives its borrowed screenshot (the `shortcut:` in `cover`).
    pub(super) fn cover_texture(&self, ui: &Ui, item: &Listing, size: egui::Vec2, in_sight: bool) -> Option<egui::load::SizedTexture> {
        let points = (size.x.max(size.y) / COVER_STEP).ceil() * COVER_STEP;
        if let Some(picture) = self.texture(ui.ctx(), item.cover_url(), points, in_sight) {
            return Some(egui::load::SizedTexture::from_handle(picture));
        }
        match egui::Image::new(self.apps.source(item)?).load_for_size(ui.ctx(), size) {
            Ok(egui::load::TexturePoll::Ready { texture }) => Some(texture),
            _ => None,
        }
    }

    /// A listing's cover inside `rect`, whole and in its own proportions, on the tile's surface:
    /// the one craft.ing names, or else the lead screenshot of the Craft app the listing stands
    /// for (`app_shots`). Until a cover arrives and is decoded, and when none could be had or it
    /// does not decode, the listing's tile stands in.
    pub(super) fn cover(&self, ui: &mut Ui, item: &Listing, rect: egui::Rect, t: &Tokens) {
        ui.painter().rect_filled(rect, 0.0, t.context_surface);
        let points = (rect.width().max(rect.height()) / COVER_STEP).ceil() * COVER_STEP;
        let Some(picture) = self.texture(ui.ctx(), item.cover_url(), points, ui.is_rect_visible(rect)) else {
            // shortcut: an app's screenshot is decoded by egui's own loader at its full size, as
            // the details drawer decodes the same bytes, and is outside `budget`. There is at most
            // one per Craft app. Upgrade to `decode.rs` if listings ever borrow more than that.
            if let Some(shot) = self.apps.source(item) {
                let image = egui::Image::new(shot).fit_to_exact_size(rect.size());
                if let Some(size) = image.load_and_calc_size(ui, rect.size()) {
                    image.paint_at(ui, egui::Rect::from_center_size(rect.center(), size));
                    return;
                }
            }
            let tile = egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(64.0_f32.min(rect.height())));
            ui.scope_builder(egui::UiBuilder::new().max_rect(tile), |ui| self.tile(ui, item, tile.width(), t));
            return;
        };
        let size = picture.size_vec2();
        let fit = (rect.width() / size.x).min(rect.height() / size.y);
        egui::Image::new(egui::load::SizedTexture::from_handle(picture)).paint_at(ui, egui::Rect::from_center_size(rect.center(), size * fit));
    }
}
