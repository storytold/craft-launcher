//! Tests for the Extensions page's pictures: what is asked for, what is kept and what is drawn.
use std::sync::Mutex;
use std::sync::mpsc::Sender;

use artcraft_launcher_core::extensions::Listing;
use artcraft_launcher_core::protocol::{Backend, Capabilities, Command, Event};

use super::tests::listing;
use super::thumbs::Thumbs;

/// A whole 2 by 2 PNG, made for these tests with Pillow.
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x02\0\0\0\x02\x08\x02\0\0\0\xfd\xd4\x9as\0\0\0\x16IDATx\xdac<a#\xc7\xc0\xc0\xc0\xc4\xc0\xc0\xc0\xc0\xc0\0\0\x0el\x01&>\x8f\xedG\0\0\0\0IEND\xaeB`\x82";

/// A PNG that is whole as a file and holds no picture: it passes the check and does not decode.
fn undecodable() -> Vec<u8> {
    [&PNG[..33], b"\0\0\0\0IDAT\0\0\0\0\0\0\0\0IEND\0\0\0\0"].concat()
}

type Answer = (String, Result<Vec<u8>, String>);

/// Records the thumbnail addresses asked for and answers each with `bytes`, or with nothing yet
/// when there are none.
#[derive(Default)]
struct Pictures {
    asked: Mutex<Vec<Vec<String>>>,
    bytes: Option<Vec<u8>>,
    /// The requests left unanswered, kept open.
    open: Mutex<Vec<Sender<Answer>>>,
}

impl Pictures {
    fn answering(bytes: &[u8]) -> Self {
        Self { bytes: Some(bytes.to_vec()), ..Default::default() }
    }

    fn requests(&self) -> usize {
        self.asked.lock().unwrap_or_else(std::sync::PoisonError::into_inner).len()
    }
}

impl Backend for Pictures {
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
    fn extension_thumbnails(&self, urls: Vec<String>) -> Option<artcraft_launcher_core::extensions::ThumbnailReply> {
        let (tx, rx) = std::sync::mpsc::channel();
        match &self.bytes {
            Some(bytes) => {
                for url in &urls {
                    tx.send((url.clone(), Ok(bytes.clone()))).ok()?;
                }
            }
            None => self.open.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(tx),
        }
        self.asked.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(urls);
        Some(rx)
    }
}

/// A context that decodes pictures as the launcher's does.
fn context() -> egui::Context {
    let ctx = egui::Context::default();
    egui_extras::install_image_loaders(&ctx);
    ctx
}

fn hosted() -> Listing {
    let mut hosted = listing("Hosted", "hosted");
    hosted.details.icon_url = Some("/craft-apps/hosted.png".into());
    hosted
}

/// Shows `listings` until the image loader has said whether `item`'s thumbnail decodes, and
/// returns whether the thumbnail is drawn.
fn drawn(thumbs: &mut Thumbs, ctx: &egui::Context, backend: &Pictures, listings: &[Listing], item: &Listing) -> bool {
    // One frame asks; the backend here answers at once, and the next frame takes the answer.
    thumbs.sync(ctx, backend, listings);
    for _ in 0..1000 {
        thumbs.sync(ctx, backend, listings);
        if let Some(drawn) = thumbs.drawn(ctx, item) {
            return drawn;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("the image loader never answered");
}

#[test]
fn thumbnails_are_asked_for_once_from_craft_ing_only_and_only_a_picture_that_decodes_is_drawn() {
    let mut elsewhere = listing("Elsewhere", "elsewhere");
    elsewhere.details.icon_url = Some("https://example.org/icon.png".into());
    let listings = [hosted(), elsewhere, listing("Plain", "plain")];
    let cases = [
        (PNG.to_vec(), true, "a whole picture"),
        (b"<html>Sign in</html>".to_vec(), false, "a page in place of the picture"),
        (PNG[..33].to_vec(), false, "a picture cut short after its header"),
        (undecodable(), false, "a whole file that does not decode"),
    ];
    for (bytes, expected, what) in cases {
        let backend = Pictures::answering(&bytes);
        let mut thumbs = Thumbs::default();
        let ctx = context();
        assert_eq!(drawn(&mut thumbs, &ctx, &backend, &listings, &listings[0]), expected, "{what}");
        for _ in 0..4 {
            thumbs.sync(&ctx, &backend, &listings);
        }
        let asked = backend.asked.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(*asked, [vec!["https://craft.ing/craft-apps/hosted.png".to_owned()]], "one request, for the craft.ing picture only");
        assert_eq!((thumbs.drawn(&ctx, &listings[1]), thumbs.drawn(&ctx, &listings[2])), (Some(false), Some(false)));
    }
}

#[test]
fn a_picture_still_being_decoded_gives_way_to_the_icon_until_it_is_ready() {
    let backend = Pictures::answering(PNG);
    let mut thumbs = Thumbs::default();
    let ctx = context();
    let listings = [hosted()];
    // One frame asks; the backend here answers at once, and the next frame takes the answer.
    thumbs.sync(&ctx, &backend, &listings);
    thumbs.sync(&ctx, &backend, &listings);
    // The first look at a picture starts its decoding on the loader's own thread, so the answer
    // to that look is always "not yet". The listing is no app of the launcher's, so it has no
    // other picture.
    assert!(thumbs.picture(&ctx, &listings[0]).is_none(), "a picture not yet decoded is not drawn: the icon stands in");
    assert!(drawn(&mut thumbs, &ctx, &backend, &listings, &listings[0]));
    assert!(thumbs.picture(&ctx, &listings[0]).is_some(), "once decoded, the picture is drawn");
}

#[test]
fn a_listing_that_leaves_the_window_gives_up_its_picture() {
    let backend = Pictures::answering(PNG);
    let mut thumbs = Thumbs::default();
    let ctx = context();
    let (here, later) = ([hosted()], [listing("Plain", "plain")]);
    assert!(drawn(&mut thumbs, &ctx, &backend, &here, &here[0]));
    // Next: another window of the catalog is on show.
    thumbs.sync(&ctx, &backend, &later);
    assert_eq!(thumbs.drawn(&ctx, &here[0]), Some(false), "the picture is let go with its window");
    assert_eq!(backend.requests(), 1);
    // Previous: the picture is asked for again, and the backend has it on disk.
    assert!(drawn(&mut thumbs, &ctx, &backend, &here, &here[0]));
    assert_eq!(backend.requests(), 2);
}

#[test]
fn a_page_that_asked_for_thumbnails_looks_for_them_again_without_being_touched() {
    let backend = Pictures::default();
    let mut thumbs = Thumbs::default();
    let ctx = egui::Context::default();
    let mut frame = |listings: &[Listing]| {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| thumbs.sync(ui.ctx(), &backend, listings));
        output.textures_delta.clear();
        output.viewport_output.get(&egui::ViewportId::ROOT).map(|viewport| viewport.repaint_delay)
    };
    for _ in 0..3 {
        frame(&[]);
    }
    assert_eq!(frame(&[]), Some(std::time::Duration::MAX), "an idle page asks for no frame");
    let soon = frame(&[hosted()]);
    assert_eq!(backend.requests(), 1);
    assert!(soon.is_some_and(|delay| delay < std::time::Duration::from_secs(1)), "the frame that sends the request asks for another: {soon:?}");
}
