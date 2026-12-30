//! Bundled images: each Craft App's icon and the launcher's own.

use std::sync::RwLock;

use egui::ImageSource;

struct CachedUri {
    prefix: &'static str,
    id: &'static str,
    revision: &'static str,
    uri: &'static str,
}

static URI_CACHE: RwLock<Vec<CachedUri>> = RwLock::new(Vec::new());

/// Returns a cached `'static` `bytes://` URI for a validated catalog icon so per-frame card
/// drawing does not heap-allocate a formatted string on every frame. Only called after
/// `app_icon_png` / `nightly_icon_png` validates `id`, so entries are bounded by the catalog.
fn cached_uri(prefix: &'static str, id: &str, revision: &'static str) -> &'static str {
    {
        let cache = URI_CACHE.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = cache.iter().find(|entry| entry.prefix == prefix && entry.revision == revision && entry.id == id) {
            return entry.uri;
        }
    }
    let mut cache = URI_CACHE.write().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(entry) = cache.iter().find(|entry| entry.prefix == prefix && entry.revision == revision && entry.id == id) {
        return entry.uri;
    }
    let uri: &'static str = Box::leak(format!("bytes://{prefix}/{id}/{revision}.png").into_boxed_str());
    let id_start = "bytes://".len() + prefix.len() + 1;
    let id_static = uri.get(id_start..id_start + id.len()).unwrap_or_default();
    cache.push(CachedUri { prefix, id: id_static, revision, uri });
    uri
}

/// The 128 px icon of a Craft App ([`catalog::app_icon_png`](artcraft_launcher_core::catalog::app_icon_png)).
pub fn app(id: &str) -> Option<ImageSource<'static>> {
    let png = artcraft_launcher_core::catalog::app_icon_png(id)?;
    let revision = icon_revision(id);
    Some(ImageSource::Bytes { uri: cached_uri("app-icons", id, revision).into(), bytes: png.into() })
}

fn icon_revision(id: &str) -> &'static str {
    artcraft_launcher_core::hosted_catalog::metadata(id).map_or("bundled", |m| m.icon_sha256.as_str())
}

pub(crate) fn custom(ctx: &egui::Context, id: &str) -> Option<egui::TextureHandle> {
    ctx.data(|data| data.get_temp(egui::Id::unique(("custom-app-icon", id))))
}

/// The person's own icon for the app in greys, while the app is not installed.
fn custom_grey(ctx: &egui::Context, id: &str) -> Option<egui::TextureHandle> {
    ctx.data(|data| data.get_temp(egui::Id::unique(("grey-custom-app-icon", id))))
}

/// Sets or removes the person's own icon for the app. Its grey copy is made here, since a
/// texture's pixels cannot be read back later.
pub(crate) fn set_custom(ctx: &egui::Context, id: &str, image: Option<egui::ColorImage>) {
    let (key, grey_key) = (egui::Id::unique(("custom-app-icon", id)), egui::Id::unique(("grey-custom-app-icon", id)));
    if let Some(image) = image {
        let grey = ctx.load_texture(format!("grey-custom-app-icon-{id}"), in_greys(&image), egui::TextureOptions::LINEAR);
        let handle = ctx.load_texture(format!("custom-app-icon-{id}"), image, egui::TextureOptions::LINEAR);
        ctx.data_mut(|data| {
            data.insert_temp(key, handle);
            data.insert_temp(grey_key, grey);
        });
    } else {
        ctx.data_mut(|data| {
            data.remove::<egui::TextureHandle>(key);
            data.remove::<egui::TextureHandle>(grey_key);
        });
    }
}

fn in_greys(image: &egui::ColorImage) -> egui::ColorImage {
    let mut pixels: Vec<u8> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
    desaturate(&mut pixels);
    egui::ColorImage::from_rgba_premultiplied(image.size, &pixels)
}

/// A Craft App's icon: in colour, or in greys for an app that is not installed. The grey copy is
/// made once per app from the same picture, bundled or the person's own, and kept in the context.
/// The colour picture loads on demand when `in_colour` is requested, rather than pre-decoding
/// every uninstalled app's colour icon on startup.
pub fn app_image(ctx: &egui::Context, id: &str, in_colour: bool) -> Option<egui::Image<'static>> {
    if let Some(custom) = if in_colour { custom(ctx, id) } else { custom_grey(ctx, id) } {
        return Some(egui::Image::new(&custom));
    }
    if in_colour {
        return app(id).map(egui::Image::new);
    }
    let key = egui::Id::unique(("grey-app-icon", id, icon_revision(id)));
    if let Some(texture) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(key)) {
        return Some(egui::Image::new(&texture));
    }
    let bytes = artcraft_launcher_core::catalog::app_icon_png(id)?;
    let picture = image::load_from_memory(bytes).ok()?.to_rgba8();
    let size = [picture.width() as usize, picture.height() as usize];
    let mut pixels = picture.into_raw();
    desaturate(&mut pixels);
    let texture =
        ctx.load_texture(format!("grey-app-icon-{id}"), egui::ColorImage::from_rgba_unmultiplied(size, &pixels), egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(key, texture.clone()));
    Some(egui::Image::new(&texture))
}

/// Turns RGBA pixels grey by their luminance, leaving the alpha as it was.
fn desaturate(pixels: &mut [u8]) {
    let (pixels, _) = pixels.as_chunks_mut::<4>();
    for p in pixels {
        let grey = (0.299 * f32::from(p[0]) + 0.587 * f32::from(p[1]) + 0.114 * f32::from(p[2])).round() as u8;
        p[..3].fill(grey);
    }
}

/// The ArtCraft wordmark, as supplied: dark ink for light backgrounds, white for dark ones.
/// An ArtCraft trademark, not covered by the MIT/Apache license (`docs/brand/LICENSE-brand.txt`).
pub fn artcraft_logo(dark_background: bool) -> ImageSource<'static> {
    if dark_background {
        egui::include_image!("../../../docs/brand/artcraft-logo-white.svg")
    } else {
        egui::include_image!("../../../docs/brand/artcraft-logo.svg")
    }
}

/// A part of the ArtCraft logo in white, for tinting (`assets/logo-parts/README.md`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogoPart {
    /// The "A" alone, in the mark's square view box.
    A,
    /// The wordmark's "A", in the wordmark's view box.
    WordmarkA,
    /// The wordmark's letters, in the wordmark's view box.
    WordmarkLetters,
}

/// The picture of `part`. ArtCraft trademarks, like [`artcraft_logo`].
pub fn logo_part(part: LogoPart) -> ImageSource<'static> {
    match part {
        LogoPart::A => egui::include_image!("../../../assets/logo-parts/a.svg"),
        LogoPart::WordmarkA => egui::include_image!("../../../assets/logo-parts/wordmark-a.svg"),
        LogoPart::WordmarkLetters => egui::include_image!("../../../assets/logo-parts/wordmark-letters.svg"),
    }
}

/// The ArtCraft wordmark's width / height (its SVG view box: 1038.05 × 108).
pub const ARTCRAFT_LOGO_ASPECT: f32 = 1038.05 / 108.0;

/// A social service's logo (Simple Icons, white, for tinting), by its name in `catalog::SOCIAL`.
pub fn social(service: &str) -> Option<ImageSource<'static>> {
    Some(match service {
        "X" => egui::include_image!("../../../assets/social/x.svg"),
        "YouTube" => egui::include_image!("../../../assets/social/youtube.svg"),
        "TikTok" => egui::include_image!("../../../assets/social/tiktok.svg"),
        "Instagram" => egui::include_image!("../../../assets/social/instagram.svg"),
        "GitHub" => egui::include_image!("../../../assets/social/github.svg"),
        "Discord" => egui::include_image!("../../../assets/social/discord.svg"),
        "Website" => egui::include_image!("../../../assets/social/globe.svg"),
        "LinkedIn" => egui::include_image!("../../../assets/social/linkedin.svg"),
        _ => return None,
    })
}

/// The Lucide glyphs specified for launcher controls. Tint at the point of use.
pub fn glyph(name: &str) -> Option<ImageSource<'static>> {
    Some(match name {
        "arrow-right" => egui::include_image!("../../../assets/ui-icons/arrow-right.svg"),
        "arrow-up" => egui::include_image!("../../../assets/ui-icons/arrow-up.svg"),
        "arrow-up-right" => egui::include_image!("../../../assets/ui-icons/arrow-up-right.svg"),
        "bell" => egui::include_image!("../../../assets/ui-icons/bell.svg"),
        "boxes" => egui::include_image!("../../../assets/ui-icons/boxes.svg"),
        "check" => egui::include_image!("../../../assets/ui-icons/check.svg"),
        "chevron-down" => egui::include_image!("../../../assets/ui-icons/chevron-down.svg"),
        "copy" => egui::include_image!("../../../assets/ui-icons/copy.svg"),
        "download" => egui::include_image!("../../../assets/ui-icons/download.svg"),
        "ellipsis" => egui::include_image!("../../../assets/ui-icons/ellipsis.svg"),
        "grid-3x3" => egui::include_image!("../../../assets/ui-icons/grid-3x3.svg"),
        "layout-grid" => egui::include_image!("../../../assets/ui-icons/layout-grid.svg"),
        "list" => egui::include_image!("../../../assets/ui-icons/list.svg"),
        "minus" => egui::include_image!("../../../assets/ui-icons/minus.svg"),
        "paintbrush" => egui::include_image!("../../../assets/ui-icons/paintbrush.svg"),
        "palette" => egui::include_image!("../../../assets/ui-icons/palette.svg"),
        "pipette" => egui::include_image!("../../../assets/ui-icons/pipette.svg"),
        "plus" => egui::include_image!("../../../assets/ui-icons/plus.svg"),
        "puzzle" => egui::include_image!("../../../assets/ui-icons/puzzle.svg"),
        "refresh-cw" => egui::include_image!("../../../assets/ui-icons/refresh-cw.svg"),
        "search" => egui::include_image!("../../../assets/ui-icons/search.svg"),
        "settings" => egui::include_image!("../../../assets/ui-icons/settings.svg"),
        "sliders" => egui::include_image!("../../../assets/ui-icons/sliders.svg"),
        "sliders-horizontal" => egui::include_image!("../../../assets/ui-icons/sliders-horizontal.svg"),
        "square" => egui::include_image!("../../../assets/ui-icons/square.svg"),
        "star" => egui::include_image!("../../../assets/ui-icons/star.svg"),
        "star-filled" => egui::include_image!("../../../assets/ui-icons/star-filled.svg"),
        "x" => egui::include_image!("../../../assets/ui-icons/x.svg"),
        _ => return None,
    })
}

/// The header's Settings gear (Lucide, white, for tinting).
pub fn settings() -> ImageSource<'static> {
    egui::include_image!("../../../assets/ui-icons/settings.svg")
}

/// The header's announcements bell (Lucide, white, for tinting).
pub fn bell() -> ImageSource<'static> {
    egui::include_image!("../../../assets/ui-icons/bell.svg")
}

pub(crate) fn platform(name: &str) -> Option<ImageSource<'static>> {
    Some(match name {
        "macOS" => egui::include_image!("../../../assets/ui-icons/apple.svg"),
        "Windows" => egui::include_image!("../../../assets/ui-icons/windows.svg"),
        "Linux" => egui::include_image!("../../../assets/ui-icons/linux.svg"),
        "FreeBSD" => egui::include_image!("../../../assets/ui-icons/freebsd.svg"),
        name if name.eq_ignore_ascii_case("web") => social("Website")?,
        _ => return None,
    })
}

/// The ArtCraft "A" mark in blue, as supplied: the launcher's app icon and getartcraft.com's favicon.
pub fn artcraft_mark() -> ImageSource<'static> {
    egui::include_image!("../../../docs/brand/artcraft-mark.svg")
}

fn nightly_icon_revision(id: &str) -> &'static str {
    artcraft_launcher_core::hosted_catalog::metadata(id).and_then(|m| m.nightly_icon_sha256.as_deref()).unwrap_or("bundled")
}

/// Deep-background nightly artwork: prefers the signed hosted catalog's nightly icon from
/// `getartcraft.com/launcher-nightly-icons/` (or the verified build-time copy), falling back to
/// static bundled artwork for offline snapshots and the launcher's own icon.
/// Community or future unknown brands retain their supplied artwork, never a runtime tint.
fn nightly_app(id: &str) -> Option<ImageSource<'static>> {
    if let Some(png) = artcraft_launcher_core::catalog::nightly_icon_png(id) {
        let revision = nightly_icon_revision(id);
        return Some(ImageSource::Bytes { uri: cached_uri("nightly-icons", id, revision).into(), bytes: png.into() });
    }
    Some(match id {
        "photocraft" => egui::include_image!("../../../assets/nightly-icons/photocraft.png"),
        "vectorcraft" => egui::include_image!("../../../assets/nightly-icons/vectorcraft.png"),
        "filmcraft" => egui::include_image!("../../../assets/nightly-icons/filmcraft.png"),
        "lightcraft" => egui::include_image!("../../../assets/nightly-icons/lightcraft.png"),
        "pdfcraft" => egui::include_image!("../../../assets/nightly-icons/pdfcraft.png"),
        "effectcraft" => egui::include_image!("../../../assets/nightly-icons/effectcraft.png"),
        "anicraft" => egui::include_image!("../../../assets/nightly-icons/anicraft.png"),
        "designcraft" => egui::include_image!("../../../assets/nightly-icons/designcraft.png"),
        "figcraft" => egui::include_image!("../../../assets/nightly-icons/figcraft.png"),
        "soundcraft" => egui::include_image!("../../../assets/nightly-icons/soundcraft.png"),
        "wordcraft" => egui::include_image!("../../../assets/nightly-icons/wordcraft.png"),
        "deckcraft" => egui::include_image!("../../../assets/nightly-icons/deckcraft.png"),
        "cadcraft" => egui::include_image!("../../../assets/nightly-icons/cadcraft.png"),
        "gridcraft" => egui::include_image!("../../../assets/nightly-icons/gridcraft.png"),
        "texturecraft" => egui::include_image!("../../../assets/nightly-icons/texturecraft.png"),
        "materialcraft" => egui::include_image!("../../../assets/nightly-icons/materialcraft.png"),
        "stencilcraft" => egui::include_image!("../../../assets/nightly-icons/stencilcraft.png"),
        "craft-anything" => egui::include_image!("../../../assets/nightly-icons/craft-anything.png"),
        artcraft_launcher_core::catalog::LAUNCHER_ID => egui::include_image!("../../../assets/nightly-icons/artcraft-launcher.png"),
        _ => return app(id),
    })
}

/// Nightly-only artwork; the explicit translated Developer Build tag stays beside the title.
/// Stable cards and the ordinary Launcher's Settings hero never use these sources.
pub(crate) fn nightly_icon(ui: &mut egui::Ui, id: &str, name: &str, size: f32) {
    let Some(source) = nightly_app(id) else { return };
    let name = format!("{name} · {}", tl!("Developer Build"));
    ui.add(egui::Image::new(source).fit_to_exact_size(egui::Vec2::splat(size)).alt_text(crate::i18n::fmt(tl!("{name} icon"), &[("name", &name)])));
}

#[cfg(test)]
mod tests {
    use super::{app, app_image, desaturate, in_greys, nightly_app, nightly_icon_revision, set_custom};

    #[test]
    fn a_custom_icon_is_grey_while_its_app_is_not_installed() {
        let ctx = egui::Context::default();
        let texture = |in_colour| match app_image(&ctx, "photocraft", in_colour).unwrap().source(&ctx) {
            egui::ImageSource::Texture(texture) => Some(texture.id),
            _ => None,
        };
        let bundled_grey = texture(false);
        let red = egui::ColorImage::filled([2, 2], egui::Color32::RED);
        assert!(in_greys(&red).pixels.iter().all(|p| p.r() == p.g() && p.g() == p.b() && p.a() == 255));
        set_custom(&ctx, "photocraft", Some(red));
        assert!(texture(true).is_some() && texture(false).is_some());
        assert!(texture(false) != texture(true) && texture(false) != bundled_grey, "the grey copy is of the custom icon");
        set_custom(&ctx, "photocraft", None);
        assert_eq!(texture(false), bundled_grey, "Reset brings the bundled icon back, grey too");
    }

    #[test]
    fn nightly_icon_falls_back_to_bundled_or_app_icon_when_unactivated() {
        assert_eq!(nightly_icon_revision("photocraft"), "bundled");
        assert!(nightly_app("photocraft").is_some());
        assert!(nightly_app("nonexistent-app-id").is_none());

        let Some(egui::ImageSource::Bytes { bytes: stable_bytes, .. }) = app("stencilcraft") else {
            panic!("expected bundled stable bytes for stencilcraft");
        };
        let Some(egui::ImageSource::Bytes { bytes: nightly_bytes, .. }) = nightly_app("stencilcraft") else {
            panic!("expected bundled nightly bytes for stencilcraft");
        };
        assert!(nightly_bytes.as_ref() != stable_bytes.as_ref(), "stencilcraft nightly icon must differ from stable");
    }

    #[test]
    fn grey_pixels_have_no_colour_and_keep_their_alpha() {
        let mut px = [255, 0, 0, 200, 0, 128, 255, 17, 10, 10, 10, 255];
        desaturate(&mut px);
        for p in px.as_chunks::<4>().0 {
            assert!(p[0] == p[1] && p[1] == p[2], "{p:?}");
        }
        assert_eq!([px[3], px[7], px[11]], [200, 17, 255]);
        // Pure red is darker than pure white and pure grey stays put.
        assert!(px[0] < 255 && px[8] == 10);
    }

    #[test]
    fn build_time_catalog_nightly_icons_differ_from_stable_when_unactivated() {
        for id in ["boxcraft", "loopcraft", "stencilcraft"] {
            let Some(egui::ImageSource::Bytes { bytes: stable_bytes, .. }) = super::app(id) else {
                panic!("expected bundled stable bytes for {id}");
            };
            let Some(egui::ImageSource::Bytes { bytes: nightly_bytes, .. }) = nightly_app(id) else {
                panic!("expected bundled nightly bytes for {id}");
            };
            assert!(nightly_bytes.as_ref() != stable_bytes.as_ref(), "{id} nightly icon must differ from stable");
        }
    }

    #[test]
    fn uninstalled_icon_does_not_preload_colour_image_and_caches_uris() {
        use std::borrow::Cow;
        use std::sync::{Arc, Mutex};

        struct SpyImageLoader {
            loaded: Arc<Mutex<Vec<String>>>,
        }
        impl egui::load::ImageLoader for SpyImageLoader {
            fn id(&self) -> &str {
                "icons::tests::SpyImageLoader"
            }
            fn load(&self, _ctx: &egui::Context, uri: &str, _size_hint: egui::SizeHint) -> egui::load::ImageLoadResult {
                self.loaded.lock().unwrap().push(uri.to_owned());
                Ok(egui::load::ImagePoll::Ready { image: Arc::new(egui::ColorImage::filled([2, 2], egui::Color32::WHITE)) })
            }
            fn forget(&self, _uri: &str) {}
            fn forget_all(&self) {}
            fn byte_size(&self) -> usize {
                0
            }
        }

        let ctx = egui::Context::default();
        let loaded = Arc::new(Mutex::new(Vec::new()));
        ctx.add_image_loader(Arc::new(SpyImageLoader { loaded: Arc::clone(&loaded) }));

        let first = app_image(&ctx, "photocraft", false).expect("greyscale image");
        let second = app_image(&ctx, "photocraft", false).expect("cached greyscale image");
        let id_of = |img: &egui::Image<'static>| match img.source(&ctx) {
            egui::ImageSource::Texture(t) => Some(t.id),
            _ => None,
        };
        assert!(id_of(&first).is_some(), "uninstalled card gets a greyscale texture");
        assert_eq!(id_of(&first), id_of(&second), "subsequent frames reuse the cached greyscale texture");
        assert!(loaded.lock().unwrap().is_empty(), "uninstalled non-hovered card must not trigger colour image loads: {:?}", loaded.lock().unwrap());

        let colour_a = app_image(&ctx, "photocraft", true).expect("colour image");
        let colour_b = app("photocraft").expect("colour source");
        let (egui::ImageSource::Bytes { uri: uri_a, .. }, egui::ImageSource::Bytes { uri: uri_b, .. }) = (colour_a.source(&ctx), colour_b) else {
            panic!("expected bytes image sources");
        };
        assert!(matches!(uri_a, Cow::Borrowed(_)) && matches!(uri_b, Cow::Borrowed(_)), "URIs must be cached static borrows, not per-frame Strings");
        assert!(std::ptr::eq(uri_a.as_ref(), uri_b.as_ref()), "repeated calls must reuse the exact cached URI");
        assert!(colour_a.load_for_size(&ctx, egui::Vec2::splat(64.0)).is_ok());
        assert_eq!(loaded.lock().unwrap().as_slice(), [uri_a.as_ref()]);
    }
}
