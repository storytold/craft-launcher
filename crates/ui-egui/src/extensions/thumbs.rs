//! Listing thumbnails for the Extensions page, and the tile that shows one.
//!
//! The catalog names a picture per listing; the backend fetches the ones craft.ing serves itself
//! (`Listing::thumbnail_url`) and keeps them on disk. A listing with no such picture, or whose
//! picture has not arrived, is still being decoded, could not be had or does not decode, shows the
//! launcher's own icon for that app if it is one the launcher installs, and otherwise the icon of
//! its kind, so a tile is never empty.
//!
//! Invariants:
//! - Bytes are checked with `thumbnail_ok` again here, so nothing reaches egui's image loader
//!   (which allocates from the declared size) unchecked.
//! - The loader has the last word on a picture: one it cannot decode is drawn as the icon.
//! - Only the listings in sight keep their pictures. When the catalog window changes, the bytes
//!   and the textures of the listings that left are let go; the backend's copy on disk serves
//!   them again without the network.
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::mpsc::TryRecvError;

use artcraft_launcher_core::extensions::{Listing, ThumbnailReply, thumbnail_ok};
use artcraft_launcher_core::protocol::Backend;
use egui::Ui;

use crate::theme::Tokens;

/// A thumbnail that was asked for: `None` until it arrives, and for good when it could not be had.
// shortcut: a thumbnail that failed is not asked for again until the launcher restarts. Upgrade
// to a retry when the page gains a refresh action.
type Held = Option<Arc<[u8]>>;

/// How long until the page looks again for thumbnails that are on their way.
const LOOK_AGAIN: std::time::Duration = std::time::Duration::from_millis(100);

/// The name egui's image loader knows the picture fetched from `url` by.
fn uri(url: &str) -> String {
    format!("bytes://extension-thumbs/{url}")
}

#[derive(Default)]
pub(super) struct Thumbs {
    held: HashMap<String, Held>,
    reply: Option<ThumbnailReply>,
}

impl Thumbs {
    /// Takes the thumbnails that have arrived, lets go of the pictures `listings` no longer
    /// names, then asks for those of `listings` not asked for yet.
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
        self.held.retain(|url, held| {
            let keep = held.is_none() || named.contains(url);
            if !keep {
                ctx.forget_image(&uri(url));
            }
            keep
        });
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

    /// The picture fetched from `url`, once it has arrived, and what the image loader makes of it.
    fn loaded(&self, ctx: &egui::Context, url: Option<String>) -> Option<(egui::ImageSource<'static>, egui::load::TexturePoll)> {
        let url = url?;
        let bytes = self.held.get(&url)?.clone()?;
        let source = egui::ImageSource::Bytes { uri: uri(&url).into(), bytes: egui::load::Bytes::Shared(bytes) };
        let poll = egui::Image::new(source.clone()).load_for_size(ctx, egui::Vec2::splat(64.0)).ok()?;
        Some((source, poll))
    }

    /// The picture fetched from `url`, once it has arrived and the image loader has decoded it.
    /// `None` too for a picture the loader cannot decode and for one it is still decoding, so that
    /// the caller draws the listing's icon in its place. The loader asks for a frame when it has
    /// decoded a picture, so the picture takes the icon's place without input.
    fn source(&self, ctx: &egui::Context, url: Option<String>) -> Option<egui::ImageSource<'static>> {
        self.loaded(ctx, url).filter(|(_, poll)| matches!(poll, egui::load::TexturePoll::Ready { .. })).map(|(source, _)| source)
    }

    /// A listing's picture for a dialog's header: its thumbnail, or the launcher's own icon when
    /// the listing is an app the launcher installs.
    pub(super) fn picture(&self, ctx: &egui::Context, item: &Listing) -> Option<egui::ImageSource<'static>> {
        self.source(ctx, item.thumbnail_url()).or_else(|| crate::icons::app(&item.path_slug))
    }

    /// Whether the listing's thumbnail is drawn: `None` while the image loader is still decoding it.
    #[cfg(test)]
    pub(super) fn drawn(&self, ctx: &egui::Context, item: &Listing) -> Option<bool> {
        match self.loaded(ctx, item.thumbnail_url()) {
            Some((_, egui::load::TexturePoll::Pending { .. })) => None,
            loaded => Some(loaded.is_some()),
        }
    }

    /// A listing's tile, `size` square: its thumbnail, or the icon of its kind on the tile's
    /// surface. The tile is decoration; the listing's name beside it is what a screen reader reads.
    pub(super) fn tile(&self, ui: &mut Ui, item: &Listing, size: f32, t: &Tokens) {
        let (tile, _) = ui.allocate_exact_size(egui::Vec2::splat(size), egui::Sense::hover());
        if let Some(picture) = self.source(ui.ctx(), item.thumbnail_url()) {
            egui::Image::new(picture).paint_at(ui, tile);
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

    /// A listing's cover inside `rect`, whole and in its own proportions, on the tile's surface.
    /// Until the cover arrives and is decoded, and when it could not be had or does not decode,
    /// the listing's tile stands in.
    pub(super) fn cover(&self, ui: &mut Ui, item: &Listing, rect: egui::Rect, t: &Tokens) {
        ui.painter().rect_filled(rect, 0.0, t.context_surface);
        let Some(picture) = self.source(ui.ctx(), item.cover_url()) else {
            let tile = egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(64.0_f32.min(rect.height())));
            ui.scope_builder(egui::UiBuilder::new().max_rect(tile), |ui| self.tile(ui, item, tile.width(), t));
            return;
        };
        let image = egui::Image::new(picture).fit_to_exact_size(rect.size());
        if let Some(size) = image.load_and_calc_size(ui, rect.size()) {
            image.paint_at(ui, egui::Rect::from_center_size(rect.center(), size));
        }
    }
}
