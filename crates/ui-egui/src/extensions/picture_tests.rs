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

/// The page decodes its pictures itself, so a bare context is enough.
fn context() -> egui::Context {
    egui::Context::default()
}

/// A whole PNG of `width` by `height`.
fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(width, height).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    bytes.into_inner()
}

fn hosted() -> Listing {
    let mut hosted = listing("Hosted", "hosted");
    hosted.details.icon_url = Some("/craft-apps/hosted.png".into());
    hosted
}

/// `count` listings, each with a picture of its own on craft.ing.
fn numbered(count: usize) -> Vec<Listing> {
    (0..count)
        .map(|n| {
            let mut item = listing(&format!("Listing {n}"), &format!("listing-{n}"));
            item.details.icon_url = Some(format!("/craft-apps/listing-{n}.png"));
            item
        })
        .collect()
}

/// Shows `listings`, with `item` in sight, until its thumbnail is decoded or found not to
/// decode, and returns whether the thumbnail is drawn.
fn drawn(thumbs: &mut Thumbs, ctx: &egui::Context, backend: &Pictures, revision: u64, listings: &[Listing], item: &Listing) -> bool {
    // One frame asks; the backend here answers at once, and the next frame takes the answer.
    thumbs.sync(ctx, backend, revision, listings);
    for _ in 0..1000 {
        thumbs.sync(ctx, backend, revision, listings);
        if let Some(drawn) = thumbs.drawn(ctx, item) {
            return drawn;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("the decoder never answered");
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
        assert_eq!(drawn(&mut thumbs, &ctx, &backend, 0, &listings, &listings[0]), expected, "{what}");
        for _ in 0..4 {
            thumbs.sync(&ctx, &backend, 0, &listings);
        }
        let asked = backend.asked.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(*asked, [vec!["https://craft.ing/craft-apps/hosted.png".to_owned()]], "one request, for the craft.ing picture only");
        assert_eq!((thumbs.drawn(&ctx, &listings[1]), thumbs.drawn(&ctx, &listings[2])), (Some(false), Some(false)));
    }
}

/// craft.ing serves icons and covers from the same place, so the address does not tell them apart.
#[test]
fn icons_are_asked_for_before_the_larger_covers() {
    let backend = Pictures::default();
    let mut item = listing("Hosted", "hosted");
    item.details.icon_url = Some("/api/v1/project-images/z_icon".into());
    item.details.cover_url = Some("/api/v1/project-images/a_cover".into());
    Thumbs::default().sync(&context(), &backend, 0, &[item]);
    let asked = backend.asked.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(*asked, [["z_icon", "a_cover"].map(|id| format!("https://craft.ing/api/v1/project-images/{id}"))]);
}

#[test]
fn a_picture_still_being_decoded_gives_way_to_the_icon_until_it_is_ready() {
    let backend = Pictures::answering(PNG);
    let mut thumbs = Thumbs::default();
    let ctx = context();
    let listings = [hosted()];
    // One frame asks; the backend here answers at once, and the next frame takes the answer.
    thumbs.sync(&ctx, &backend, 0, &listings);
    thumbs.sync(&ctx, &backend, 0, &listings);
    // The first look at a picture has it decoded on a worker from the next frame, so the answer
    // to that look is always "not yet". The listing is no app of the launcher's, so it has no
    // other picture.
    assert!(thumbs.picture(&ctx, &listings[0]).is_none(), "a picture not yet decoded is not drawn: the icon stands in");
    assert!(drawn(&mut thumbs, &ctx, &backend, 0, &listings, &listings[0]));
    assert!(thumbs.picture(&ctx, &listings[0]).is_some(), "once decoded, the picture is drawn");
}

#[test]
fn a_listing_that_leaves_the_window_gives_up_its_picture() {
    let backend = Pictures::answering(PNG);
    let mut thumbs = Thumbs::default();
    let ctx = context();
    let (here, later) = ([hosted()], [listing("Plain", "plain")]);
    assert!(drawn(&mut thumbs, &ctx, &backend, 0, &here, &here[0]));
    // Next: another window of the catalog is on show.
    thumbs.sync(&ctx, &backend, 1, &later);
    assert_eq!(thumbs.drawn(&ctx, &here[0]), Some(false), "the picture is let go with its window");
    assert_eq!(backend.requests(), 1);
    // Previous: the picture is asked for again, and the backend has it on disk.
    assert!(drawn(&mut thumbs, &ctx, &backend, 2, &here, &here[0]));
    assert_eq!(backend.requests(), 2);
}

#[test]
fn a_page_waiting_for_thumbnails_does_not_poll_and_repaints_when_one_arrives() {
    let backend = Pictures::default();
    let mut thumbs = Thumbs::default();
    let ctx = egui::Context::default();
    let mut frame = |revision: u64, listings: &[Listing]| {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| thumbs.sync(ui.ctx(), &backend, revision, listings));
        output.textures_delta.clear();
        output.viewport_output.get(&egui::ViewportId::ROOT).map(|viewport| viewport.repaint_delay)
    };
    for _ in 0..3 {
        frame(0, &[]);
    }
    assert_eq!(frame(0, &[]), Some(std::time::Duration::MAX), "an idle page asks for no frame");
    let listings = [hosted()];
    let waiting = frame(1, &listings);
    assert_eq!(backend.requests(), 1);
    assert_eq!(waiting, Some(std::time::Duration::MAX), "waiting for thumbnails relies on backend wakeups instead of polling: {waiting:?}");
    assert_eq!(frame(1, &listings), Some(std::time::Duration::MAX), "staying pending must not schedule a polling timer");
    let sender = backend.open.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pop().unwrap();
    sender.send((listings[0].thumbnail_url().unwrap(), Ok(PNG.to_vec()))).unwrap();
    let arrived = frame(1, &listings);
    assert_eq!(arrived, Some(std::time::Duration::ZERO), "taking an arrived thumbnail requests a repaint to decode and draw it");
}

#[test]
fn a_picture_is_decoded_only_once_it_is_in_sight_and_no_larger_than_it_is_drawn() {
    let backend = Pictures::answering(&png(600, 400));
    let mut thumbs = Thumbs::default();
    let ctx = context();
    let listings = [hosted()];
    for _ in 0..4 {
        thumbs.sync(&ctx, &backend, 0, &listings);
    }
    assert_eq!((backend.requests(), thumbs.started()), (1, 0), "the picture is held, and not decoded while nothing draws it");
    assert!(drawn(&mut thumbs, &ctx, &backend, 0, &listings, &listings[0]));
    let [width, height] = thumbs.decoded_size(&listings[0]).unwrap();
    assert!(width < 600 && height < 400, "decoded smaller than the file, for its tile: {width} by {height}");
    assert!(width > height, "in the picture's own proportions: {width} by {height}");
}

#[test]
fn decoded_pictures_out_of_sight_are_let_go_past_the_budget_and_come_back_when_drawn() {
    let backend = Pictures::answering(&png(32, 32));
    let ctx = context();
    let listings = numbered(4);
    // Room for two of these pictures.
    let mut thumbs = Thumbs::with_budget(2 * 32 * 32 * 4);
    for item in &listings {
        assert!(drawn(&mut thumbs, &ctx, &backend, 0, &listings, item));
    }
    thumbs.sync(&ctx, &backend, 0, &listings);
    assert!(thumbs.kept() > 0 && thumbs.kept() <= 2 * 32 * 32 * 4, "{} bytes kept", thumbs.kept());
    assert_eq!(thumbs.decoded_size(&listings[0]), None, "the picture longest out of sight is let go");
    assert!(thumbs.decoded_size(&listings[3]).is_some(), "the picture drawn last is kept");
    assert!(drawn(&mut thumbs, &ctx, &backend, 0, &listings, &listings[0]), "a picture let go is decoded again when it is drawn");
    assert_eq!(backend.requests(), 1, "from the bytes held, with no new request");
}

#[test]
fn an_answer_from_a_decoding_since_replaced_does_not_take_the_place_of_the_picture() {
    let backend = Pictures::answering(&png(32, 32));
    let mut thumbs = Thumbs::default();
    let ctx = context();
    let listings = [hosted()];
    assert!(drawn(&mut thumbs, &ctx, &backend, 0, &listings, &listings[0]));
    let sharp = thumbs.decoded_size(&listings[0]);
    // The worker of a record let go with its window answers only now, with a smaller picture.
    thumbs.answer_late(&listings[0], egui::ColorImage::filled([4, 4], egui::Color32::WHITE));
    thumbs.sync(&ctx, &backend, 0, &listings);
    assert_eq!(thumbs.decoded_size(&listings[0]), sharp, "the picture decoded last stays");
}

#[test]
fn pictures_in_sight_past_the_budget_are_kept_smaller_and_none_is_let_go() {
    let backend = Pictures::answering(&png(32, 32));
    let ctx = context();
    let listings = numbered(4);
    // Room for two of these pictures as they are.
    let budget = 2 * 32 * 32 * 4;
    let mut thumbs = Thumbs::with_budget(budget);
    let all_in_sight = |thumbs: &Thumbs| listings.iter().filter(|item| thumbs.drawn(&ctx, item) == Some(true)).count();
    let mut settled = false;
    for _ in 0..1000 {
        let shown = all_in_sight(&thumbs);
        thumbs.sync(&ctx, &backend, 0, &listings);
        settled = shown == listings.len() && thumbs.kept() <= budget;
        if settled {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(settled, "{} bytes kept with every picture in sight", thumbs.kept());
    assert_eq!(all_in_sight(&thumbs), listings.len(), "every picture in sight is still drawn");
    // Still within the budget once the page has nothing left to decode.
    for _ in 0..20 {
        all_in_sight(&thumbs);
        thumbs.sync(&ctx, &backend, 0, &listings);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(thumbs.kept() <= budget && all_in_sight(&thumbs) == listings.len(), "{} bytes kept", thumbs.kept());
}

#[test]
fn the_pictures_kept_stay_within_the_budget_through_every_update_also_when_the_same_ones_return() {
    let backend = Pictures::answering(&png(64, 64));
    let ctx = context();
    let listings = numbered(6);
    // Room for two of these pictures as they are.
    let budget = 2 * 64 * 64 * 4;
    let mut thumbs = Thumbs::with_budget(budget);
    // Draws `in_sight` until every one of them shows its picture, and checks what is kept after
    // each update on the way, not only once the page has settled.
    let show = |thumbs: &mut Thumbs, in_sight: &[Listing], what: &str| {
        for _ in 0..1000 {
            let shown = in_sight.iter().filter(|item| thumbs.drawn(&ctx, item) == Some(true)).count();
            thumbs.sync(&ctx, &backend, 0, &listings);
            assert!(thumbs.kept() <= budget, "{} bytes kept {what}", thumbs.kept());
            if shown == in_sight.len() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("not every picture was drawn {what}");
    };
    show(&mut thumbs, &listings[..3], "with three pictures in sight");
    show(&mut thumbs, &listings[3..], "with three others in sight");
    show(&mut thumbs, &listings[..3], "with the first three back in sight");
}

#[test]
fn the_room_kept_for_a_decoding_is_never_less_than_the_picture_it_gives() {
    for (width, height, side) in [(600, 400, 64), (401, 3, 64), (3, 401, 7), (33, 31, 32), (640, 359, 128), (32, 32, 64), (5, 1000, 1)] {
        let decoded = super::decode::scaled(&png(width, height), side).unwrap();
        let (kept, room) = (decoded.size.iter().product::<usize>() * 4, super::decode::bytes_at((width, height), side));
        assert!(kept <= room, "{width} by {height} fitted to {side}: {kept} bytes decoded, room for {room}");
        assert!(room <= (side.max(1) as usize).pow(2) * 4 || (width <= side && height <= side), "no more room than a square of that side: {room}");
    }
}

#[test]
fn detaching_a_context_drops_textures_and_reuploads_without_refetching() {
    let ctx1 = context();
    let backend = Pictures::answering(PNG);
    let listings = [hosted()];
    let mut thumbs = Thumbs::default();
    assert!(drawn(&mut thumbs, &ctx1, &backend, 0, &listings, &listings[0]));
    assert!(thumbs.kept() > 0);
    assert_eq!(backend.requests(), 1);

    thumbs.detach_context();
    assert_eq!(thumbs.kept(), 0, "textures belonging to the old context must be dropped");

    let ctx2 = context();
    assert!(drawn(&mut thumbs, &ctx2, &backend, 0, &listings, &listings[0]));
    assert_eq!(backend.requests(), 1, "downloaded bytes stay cached so reopening does not refetch");
}

#[test]
fn sync_skips_scanning_listings_while_revision_is_unchanged_and_resyncs_when_it_advances() {
    fn counted<'a>(items: &'a [Listing], scans: &'a std::cell::Cell<usize>) -> impl Iterator<Item = &'a Listing> {
        items.iter().inspect(move |_| scans.set(scans.get() + 1))
    }

    let backend = Pictures::default();
    let mut thumbs = Thumbs::default();
    let ctx = context();
    let batch_one = numbered(2);
    let batch_two = numbered(3);
    let scans = std::cell::Cell::new(0usize);

    // First sync at revision 1 scans the catalog once and sends a request.
    thumbs.sync(&ctx, &backend, 1, counted(&batch_one, &scans));
    assert_eq!(scans.get(), batch_one.len());
    assert_eq!(backend.requests(), 1);

    // Repeating at revision 1 while waiting for the first batch does not re-scan listings.
    scans.set(0);
    thumbs.sync(&ctx, &backend, 1, counted(&batch_one, &scans));
    assert_eq!(scans.get(), 0, "unchanged revision must skip rescanning while waiting");

    // Advancing to revision 2 while batch 1 is still open retains against batch 2 once,
    // then finishes requesting the newly added listing once batch 1 closes.
    scans.set(0);
    thumbs.sync(&ctx, &backend, 2, counted(&batch_two, &scans));
    assert_eq!(scans.get(), batch_two.len(), "a new revision scans once to retain");
    assert_eq!(backend.requests(), 1, "still waiting on the open first batch");

    // Deliver batch 1 and close its channel.
    {
        let mut open = backend.open.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let tx = open.remove(0);
        for item in &batch_one {
            let url = item.thumbnail_url().unwrap();
            let _ = tx.send((url, Ok(PNG.to_vec())));
        }
    }

    // Next sync drains batch 1 and requests the remaining listing from revision 2.
    scans.set(0);
    thumbs.sync(&ctx, &backend, 2, counted(&batch_two, &scans));
    assert_eq!(scans.get(), batch_two.len(), "closing batch 1 completes the pending request for revision 2");
    assert_eq!(backend.requests(), 2);

    let added = batch_two[2].thumbnail_url().unwrap();
    assert_eq!(backend.asked.lock().unwrap()[1], [added], "only the new listing needs a thumbnail");

    // Close batch 2 after answering.
    {
        let mut open = backend.open.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let tx = open.remove(0);
        let url = batch_two[2].thumbnail_url().unwrap();
        let _ = tx.send((url, Ok(PNG.to_vec())));
    }

    // Steady-state frames at revision 2 drain the answer and decode without rescanning listings.
    scans.set(0);
    for _ in 0..4 {
        thumbs.sync(&ctx, &backend, 2, counted(&batch_two, &scans));
    }
    assert_eq!(scans.get(), 0, "steady-state frames at the same revision must not scan listings");

    // Advancing to revision 3 with a smaller set drops removed listings.
    scans.set(0);
    thumbs.sync(&ctx, &backend, 3, counted(&batch_two[..1], &scans));
    assert_eq!(scans.get(), 1, "advancing revision rescans to drop removed listings");
    assert_eq!(thumbs.drawn(&ctx, &batch_two[2]), Some(false));
}

#[test]
fn a_removed_listing_does_not_regain_its_picture_from_an_earlier_batch() {
    let backend = Pictures::default();
    let mut thumbs = Thumbs::default();
    let ctx = context();
    let items = numbered(2);
    thumbs.sync(&ctx, &backend, 1, &items);
    thumbs.sync(&ctx, &backend, 2, &items[..1]);
    let tx = backend.open.lock().unwrap().pop().unwrap();
    tx.send((items[1].thumbnail_url().unwrap(), Ok(PNG.to_vec()))).unwrap();
    thumbs.sync(&ctx, &backend, 2, &items[..1]);
    assert_eq!(thumbs.drawn(&ctx, &items[1]), Some(false));
}
