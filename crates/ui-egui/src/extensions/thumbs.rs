//! Listing thumbnails for the Extensions page, and the tile that shows one.
//!
//! The catalog names a picture per listing; the backend fetches the ones craft.ing serves itself
//! (`Listing::thumbnail_url`) and keeps them on disk. A listing with no such picture, or whose
//! picture has not arrived or could not be had, shows the launcher's own icon for that app if it
//! is one the launcher installs, and otherwise the icon of its kind, so a tile is never empty.
//!
//! Invariant: bytes are checked with `thumbnail_ok` again here, so nothing reaches egui's image
//! loader (which allocates from the declared size) unchecked.
use std::collections::HashMap;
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

#[derive(Default)]
pub(super) struct Thumbs {
    held: HashMap<String, Held>,
    reply: Option<ThumbnailReply>,
}

impl Thumbs {
    /// Takes the thumbnails that have arrived, then asks for those of `listings` not asked for yet.
    pub(super) fn sync(&mut self, ctx: &egui::Context, backend: &dyn Backend, listings: &[Listing]) {
        if let Some(reply) = &self.reply {
            loop {
                match reply.try_recv() {
                    Ok((url, result)) => {
                        self.held.insert(url, result.ok().filter(|bytes| thumbnail_ok(bytes)).map(Arc::from));
                        ctx.request_repaint();
                    }
                    Err(TryRecvError::Empty) => {
                        ctx.request_repaint_after(std::time::Duration::from_millis(100));
                        return;
                    }
                    Err(TryRecvError::Disconnected) => {
                        self.reply = None;
                        break;
                    }
                }
            }
        }
        let named = listings.iter().flat_map(|listing| [listing.thumbnail_url(), listing.cover_url()]).flatten();
        let mut wanted: Vec<String> = named.filter(|url| !self.held.contains_key(url)).collect();
        wanted.sort_unstable();
        wanted.dedup();
        // The small icons first; the covers are far larger.
        wanted.sort_by_key(|url| url.contains("/project-images/"));
        if wanted.is_empty() {
            return;
        }
        self.held.extend(wanted.iter().map(|url| (url.clone(), None)));
        self.reply = backend.extension_thumbnails(wanted);
    }

    /// The picture fetched from `url`, once it has arrived.
    fn source(&self, url: Option<String>) -> Option<egui::ImageSource<'static>> {
        let url = url?;
        let bytes = self.held.get(&url)?.clone()?;
        Some(egui::ImageSource::Bytes { uri: format!("bytes://extension-thumbs/{url}").into(), bytes: egui::load::Bytes::Shared(bytes) })
    }

    /// A listing's picture for a dialog's header: its thumbnail, or the launcher's own icon when
    /// the listing is an app the launcher installs.
    pub(super) fn picture(&self, item: &Listing) -> Option<egui::ImageSource<'static>> {
        self.source(item.thumbnail_url()).or_else(|| crate::icons::app(&item.path_slug))
    }

    #[cfg(test)]
    pub(super) fn has_picture(&self, item: &Listing) -> bool {
        self.source(item.thumbnail_url()).is_some()
    }

    /// A listing's tile, `size` square: its thumbnail, or the icon of its kind on the tile's
    /// surface. The tile is decoration; the listing's name beside it is what a screen reader reads.
    pub(super) fn tile(&self, ui: &mut Ui, item: &Listing, size: f32, t: &Tokens) {
        let (tile, _) = ui.allocate_exact_size(egui::Vec2::splat(size), egui::Sense::hover());
        if let Some(picture) = self.source(item.thumbnail_url()) {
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
    /// Until the cover arrives, and when it could not be had, the listing's tile stands in.
    pub(super) fn cover(&self, ui: &mut Ui, item: &Listing, rect: egui::Rect, t: &Tokens) {
        ui.painter().rect_filled(rect, 0.0, t.context_surface);
        let Some(picture) = self.source(item.cover_url()) else {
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
