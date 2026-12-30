//! The pictures the launcher fetches to show, never to run: an app's details page, and the
//! thumbnails of the Extensions listings. Opening a page fetches them once and keeps them in the
//! cache folder, so the next time (and any time offline) they come from disk.
//!
//! Invariant: a picture is checked for its kind and declared size before it is saved or handed
//! on, and a saved copy is checked again when read, so a damaged or swapped file is fetched anew.
//! A thumbnail must also be a whole file (`thumbnail_ok`), so one cut short is never kept.

use std::path::Path;

use artcraft_launcher_core::details::{AppDetails, MAX_SCREENSHOT_BYTES, looks_like_jpeg, screenshot_within_budget};
use artcraft_launcher_core::extensions::{MAX_THUMBNAIL_BYTES, thumbnail_ok};

use crate::http::{Http, PictureFailure as Failure};
use crate::paths::{Paths, write_atomic};

/// Whether an answer is a picture of the kind wanted, or why it is not.
type Check = fn(&[u8]) -> Result<(), &'static str>;

/// A details picture: a JPEG within the pixel budget.
fn jpeg(bytes: &[u8]) -> Result<(), &'static str> {
    // A captive portal's login page or a proxy's error page arrives as a 200: don't keep it.
    if !looks_like_jpeg(bytes) {
        return Err("the answer isn't a JPEG picture");
    }
    // A small JPEG can declare enormous dimensions; the image loader allocates from the header
    // before decoding, so refuse anything outside the pixel budget before it is shown or saved.
    if !screenshot_within_budget(bytes) {
        return Err("the picture's dimensions are too large");
    }
    Ok(())
}

/// A listing thumbnail: a small, whole PNG, JPEG or WebP.
fn thumbnail(bytes: &[u8]) -> Result<(), &'static str> {
    if thumbnail_ok(bytes) { Ok(()) } else { Err("the answer isn't a small, whole PNG, JPEG or WebP picture") }
}

/// The picture saved at `saved`, if there is one, it is at most `max` bytes and it passes `check`.
/// A damaged or swapped file is ignored, and the picture is fetched again over it.
fn saved_as(saved: &Path, max: usize, check: Check) -> Option<Vec<u8>> {
    crate::hosted_catalog::read_capped(saved, max).filter(|bytes| check(bytes).is_ok())
}

/// The details picture saved at `saved`.
fn saved_copy(saved: &Path) -> Option<Vec<u8>> {
    saved_as(saved, MAX_SCREENSHOT_BYTES, jpeg)
}

/// Asks `get` for the picture at `url` and saves it at `saved` once it passes `check`. A saved
/// file that can't be written is only a missed cache: the picture is still shown.
fn download_as(get: impl Fn(&str) -> Result<Option<Vec<u8>>, Failure>, url: &str, saved: &Path, check: Check) -> Result<Vec<u8>, Failure> {
    let Some(bytes) = get(url)? else { return Err(Failure::Picture("this picture isn't published".into())) };
    check(&bytes).map_err(|why| Failure::Picture(why.into()))?;
    if let Err(e) = write_atomic(saved, &bytes) {
        log::warn!("couldn't keep {}: {e}", saved.display());
    }
    Ok(bytes)
}

/// Downloads the details picture at `url` and saves it at `saved`.
fn download(http: &Http, url: &str, saved: &Path) -> Result<Vec<u8>, Failure> {
    download_as(|url| http.get_bytes(url, MAX_SCREENSHOT_BYTES).map_err(Failure::Network), url, saved, jpeg)
}

/// The thumbnail at each of `urls`, handed to `emit` one by one as it is had. As with
/// [`fetch_all`], a saved copy needs no network, and once the network or the server has failed
/// the thumbnails still to fetch fail at once with the same reason. A picture refused at its own
/// address (too many bytes, a redirect) doesn't hold the others back.
///
/// shortcut: a saved thumbnail is kept until the cache is cleared, so a picture craft.ing changes
/// under the same address stays the old one. Upgrade when the catalog carries a digest per picture.
pub fn fetch_thumbnails(http: Option<&Http>, paths: &Paths, urls: &[String], emit: impl FnMut(&str, Result<Vec<u8>, String>)) {
    let get = |url: &str| match http {
        Some(http) => http.extension_picture(url),
        None => Err(Failure::Network("HTTPS isn't available".into())),
    };
    fetch_thumbnails_with(get, paths, urls, emit);
}

/// One thumbnail's answer: its address, then its bytes or why it could not be had.
type Answer = (String, Result<Vec<u8>, String>);

/// Splits `urls` between up to `workers` workers and hands each share to `start`, which starts a
/// worker that answers its share on the sender it is given. A share whose worker cannot start is
/// answered here with the reason, so every address is answered once whatever starts.
pub(crate) fn share_thumbnails(
    urls: &[String],
    workers: usize,
    answers: &std::sync::mpsc::Sender<Answer>,
    mut start: impl FnMut(Vec<String>, std::sync::mpsc::Sender<Answer>) -> std::io::Result<()>,
) {
    for worker in 0..workers.min(urls.len()) {
        let share: Vec<String> = urls.iter().skip(worker).step_by(workers).cloned().collect();
        if let Err(error) = start(share.clone(), answers.clone()) {
            for url in share {
                let _ = answers.send((url, Err(format!("the thumbnail worker could not start: {error}"))));
            }
        }
    }
}

/// [`fetch_thumbnails`], asking `get` for each picture that is not saved.
fn fetch_thumbnails_with(
    get: impl Fn(&str) -> Result<Option<Vec<u8>>, Failure>,
    paths: &Paths,
    urls: &[String],
    mut emit: impl FnMut(&str, Result<Vec<u8>, String>),
) {
    let mut failed: Option<String> = None;
    for url in urls {
        let saved = paths.extension_thumbnail(url);
        if let Some(bytes) = saved_as(&saved, MAX_THUMBNAIL_BYTES, thumbnail) {
            emit(url, Ok(bytes));
            continue;
        }
        if let Some(why) = &failed {
            emit(url, Err(why.clone()));
            continue;
        }
        emit(
            url,
            download_as(&get, url, &saved, thumbnail).map_err(|failure| match failure {
                Failure::Network(why) => {
                    failed = Some(why.clone());
                    why
                }
                Failure::Picture(why) => why,
            }),
        );
    }
}

/// Try the fallback for the same picture before treating the primary failure as network-wide.
fn download_with_fallback(http: &Http, url: &str, fallback: Option<&str>, saved: &Path) -> Result<Vec<u8>, Failure> {
    download(http, url, saved).or_else(|primary| match fallback {
        Some(fallback) => download(http, fallback, saved).map_err(|err| if matches!(err, Failure::Picture(_)) { err } else { primary }),
        None => Err(primary),
    })
}

/// Every picture of `details`, lead first, handed to `emit` one by one as it is had. Saved copies
/// need no network. Once the network or the server has failed, the pictures still to fetch fail at
/// once with the same reason instead of each waiting for its own timeout; saved ones are still
/// served. A picture that is merely missing doesn't hold the others back.
pub fn fetch_all(http: Option<&Http>, paths: &Paths, details: &AppDetails, mut emit: impl FnMut(&'static str, Result<Vec<u8>, String>)) {
    let mut failed: Option<String> = None;
    for shot in details.shots {
        let saved = paths.screenshot(details.id, shot.key);
        if let Some(bytes) = saved_copy(&saved) {
            emit(shot.key, Ok(bytes));
            continue;
        }
        if let Some(why) = &failed {
            emit(shot.key, Err(why.clone()));
            continue;
        }
        let result = match (http, details.screenshot_url(shot.key)) {
            (Some(http), Some(url)) => download_with_fallback(http, &url, details.screenshot_fallback_url(shot.key).as_deref(), &saved),
            (None, _) => Err(Failure::Network("HTTPS isn't available".into())),
            (_, None) => Err(Failure::Picture("this page has no such picture".into())),
        };
        let result = result.map_err(|failure| {
            let why = match failure {
                Failure::Network(why) => {
                    failed = Some(why.clone());
                    why
                }
                Failure::Picture(why) => why,
            };
            log::warn!("picture {}/{} unavailable: {why}", details.id, shot.key);
            why
        });
        emit(shot.key, result);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::tests::{Reply, serve};

    /// A body that reads as a valid, in-budget JPEG (SOI · APP0 · SOF0 declaring 1200×750), padded
    /// to a realistic size. Its address on the test server is returned alongside where used.
    fn jpeg() -> Vec<u8> {
        let mut bytes = vec![0xFF, 0xD8]; // SOI
        bytes.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00]); // APP0, length 4
        bytes.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x11, 0x08]); // SOF0, length 17, precision 8
        bytes.extend_from_slice(&750u16.to_be_bytes()); // height
        bytes.extend_from_slice(&1200u16.to_be_bytes()); // width
        bytes.extend((0..5_000u32).map(|i| (i % 251) as u8));
        bytes
    }

    /// A tiny JPEG whose SOF0 declares a pathological 65535×65535, to exercise the pixel budget.
    fn huge_jpeg() -> Vec<u8> {
        let mut bytes = vec![0xFF, 0xD8];
        bytes.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x11, 0x08]);
        bytes.extend_from_slice(&65535u16.to_be_bytes());
        bytes.extend_from_slice(&65535u16.to_be_bytes());
        bytes.extend_from_slice(&[0x03, 0x01, 0x11, 0x00]);
        bytes
    }

    #[test]
    fn a_downloaded_picture_is_saved_where_it_will_be_read_from() {
        let dir = tempfile::tempdir().unwrap();
        let saved = dir.path().join("x").join("pic.jpg");
        let http = Http::new().unwrap();
        let (url, _) = serve(jpeg(), vec![Reply::Full]);
        assert_eq!(download(&http, &url, &saved).unwrap(), jpeg());
        assert_eq!(saved_copy(&saved), Some(jpeg()));
    }

    #[test]
    fn screenshot_fallback_recovers_and_missing_fallback_is_picture_specific() {
        let dir = tempfile::tempdir().unwrap();
        let saved = dir.path().join("pic.jpg");
        let http = Http::new().unwrap();
        let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let primary = format!("http://{gone}/pic.jpg");
        let (fallback, _) = serve(jpeg(), vec![Reply::Full]);
        assert_eq!(download_with_fallback(&http, &primary, Some(&fallback), &saved).unwrap(), jpeg());
        assert_eq!(saved_copy(&saved), Some(jpeg()));
        let (missing, _) = serve(Vec::new(), vec![Reply::Missing]);
        assert!(matches!(download_with_fallback(&http, &primary, Some(&missing), &saved), Err(Failure::Picture(_))));
    }

    #[test]
    fn what_is_not_a_picture_is_not_kept() {
        let dir = tempfile::tempdir().unwrap();
        let saved = dir.path().join("pic.jpg");
        let http = Http::new().unwrap();
        let (url, _) = serve(b"<html>Sign in to the Wi-Fi</html>".to_vec(), vec![Reply::Full]);
        assert_eq!(download(&http, &url, &saved), Err(Failure::Picture("the answer isn't a JPEG picture".into())));
        assert!(!saved.exists());
        let (url, _) = serve(Vec::new(), vec![Reply::Missing]);
        assert_eq!(download(&http, &url, &saved), Err(Failure::Picture("this picture isn't published".into())));
        assert!(!saved.exists());
        // A server that can't be reached is the network's failure, not this picture's.
        let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        assert!(matches!(download(&http, &format!("http://{gone}/pic.jpg"), &saved), Err(Failure::Network(_))));
    }

    #[test]
    fn a_picture_declaring_enormous_dimensions_is_refused_and_not_saved() {
        let dir = tempfile::tempdir().unwrap();
        let saved = dir.path().join("pic.jpg");
        let http = Http::new().unwrap();
        let (url, _) = serve(huge_jpeg(), vec![Reply::Full]);
        assert_eq!(download(&http, &url, &saved), Err(Failure::Picture("the picture's dimensions are too large".into())));
        assert!(!saved.exists());
        // Even if one is already on disk (e.g. from an older build), it is ignored.
        std::fs::create_dir_all(saved.parent().unwrap()).unwrap();
        std::fs::write(&saved, huge_jpeg()).unwrap();
        assert_eq!(saved_copy(&saved), None, "an oversized saved copy is not trusted");
    }

    #[test]
    fn a_damaged_saved_copy_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let saved = dir.path().join("pic.jpg");
        assert_eq!(saved_copy(&saved), None, "nothing saved");
        std::fs::write(&saved, b"<html>oops</html>").unwrap();
        assert_eq!(saved_copy(&saved), None, "not a JPEG");
        std::fs::write(&saved, vec![0xFF; MAX_SCREENSHOT_BYTES + 1]).unwrap();
        assert_eq!(saved_copy(&saved), None, "too big");
        std::fs::write(&saved, jpeg()).unwrap();
        assert_eq!(saved_copy(&saved), Some(jpeg()));
    }

    /// A whole 2 by 2 PNG, made for these tests with Pillow.
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x02\0\0\0\x02\x08\x02\0\0\0\xfd\xd4\x9as\0\0\0\x16IDATx\xdac<a#\xc7\xc0\xc0\xc0\xc4\xc0\xc0\xc0\xc0\xc0\0\0\x0el\x01&>\x8f\xedG\0\0\0\0IEND\xaeB`\x82";

    #[test]
    fn a_thumbnail_is_checked_kept_and_read_back_without_the_network() {
        let paths = Paths::under(tempfile::tempdir().unwrap().path());
        let http = Http::new().unwrap();
        let (picture, _) = serve(PNG.to_vec(), vec![Reply::Full]);
        let (page, _) = serve(b"<html>Sign in to the Wi-Fi</html>".to_vec(), vec![Reply::Full]);
        // The picture's header alone: it names a size, and no picture follows.
        let (cut_short, _) = serve(PNG[..33].to_vec(), vec![Reply::Full]);
        let get = |url: &str| http.picture_bytes(url, MAX_THUMBNAIL_BYTES);
        let kept = paths.extension_thumbnail(&picture);
        assert_eq!(download_as(get, &picture, &kept, thumbnail).unwrap(), PNG);
        for not_whole in [&page, &cut_short] {
            let refused = paths.extension_thumbnail(not_whole);
            assert!(matches!(download_as(get, not_whole, &refused, thumbnail), Err(Failure::Picture(_))));
            assert!(!refused.exists(), "what is not a whole picture is not kept");
        }
        // One kept by an older build is not trusted either.
        let old = paths.extension_thumbnail(&cut_short);
        write_atomic(&old, &PNG[..33]).unwrap();
        assert_eq!(saved_as(&old, MAX_THUMBNAIL_BYTES, thumbnail), None);
        // With no network the kept one is still served, and the other fails without waiting.
        let mut seen = Vec::new();
        fetch_thumbnails(None, &paths, &[picture.clone(), page.clone()], |url, result| seen.push((url.to_owned(), result)));
        assert_eq!(seen[0], (picture, Ok(PNG.to_vec())));
        assert!(seen[1].0 == page && seen[1].1.is_err());
    }

    #[test]
    fn a_thumbnail_whose_worker_cannot_start_is_still_answered() {
        let urls: Vec<String> = (0..7).map(|n| format!("https://craft.ing/craft-apps/{n}.png")).collect();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut started = 0;
        // The second worker cannot start; the others answer their share as a worker would.
        share_thumbnails(&urls, 3, &tx, |share, tx| {
            started += 1;
            if started == 2 {
                return Err(std::io::Error::other("no more threads"));
            }
            for url in share {
                let _ = tx.send((url, Ok(Vec::new())));
            }
            Ok(())
        });
        drop(tx);
        let answers: Vec<_> = rx.iter().collect();
        let mut answered: Vec<_> = answers.iter().map(|(url, _)| url.clone()).collect();
        answered.sort();
        assert_eq!(answered, urls, "every address is answered once");
        let failed: Vec<_> = answers.iter().filter(|(_, result)| result.is_err()).map(|(url, _)| url.as_str()).collect();
        assert_eq!(failed, [&urls[1], &urls[4]], "only the share of the worker that did not start fails");
    }

    #[test]
    fn a_picture_refused_at_its_own_address_does_not_stop_the_others() {
        let paths = Paths::under(tempfile::tempdir().unwrap().path());
        let http = Http::new().unwrap();
        let (too_big, _) = serve(vec![0; PNG.len() + 1], vec![Reply::Full]);
        let (moved, _) = serve(Vec::new(), vec![Reply::Redirect]);
        let (picture, _) = serve(PNG.to_vec(), vec![Reply::Full]);
        let get = |url: &str| http.picture_bytes(url, PNG.len());
        let mut seen = Vec::new();
        fetch_thumbnails_with(get, &paths, &[too_big, moved, picture], |_, result| seen.push(result));
        assert!(seen[0].is_err() && seen[1].is_err(), "more bytes than allowed, then a redirect, which is not followed");
        assert_eq!(seen[2].as_deref(), Ok(PNG), "the picture after them is still fetched");
        // A server that can't be reached is the network's failure: the rest are not asked for.
        let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let (never, asked) = serve(PNG.to_vec(), vec![Reply::Full]);
        let mut seen = Vec::new();
        fetch_thumbnails_with(get, &paths, &[format!("http://{gone}/a.png"), never], |_, result| seen.push(result));
        assert!(seen[0].is_err() && seen[1].is_err());
        assert!(asked.lock().unwrap().is_empty(), "no request after the network failed");
    }

    #[test]
    fn saved_pictures_need_no_network_and_a_failure_ends_the_run() {
        let paths = Paths::under(tempfile::tempdir().unwrap().path());
        let page = AppDetails::by_id("photocraft").unwrap();
        // The second picture is saved already; the first and the others need the network, which is not there.
        let second = paths.screenshot(page.id, page.shots[1].key);
        write_atomic(&second, &jpeg()).unwrap();
        let mut seen = Vec::new();
        fetch_all(None, &paths, page, |key, result| seen.push((key, result)));
        let keys: Vec<_> = seen.iter().map(|(k, _)| *k).collect();
        assert_eq!(keys, page.shots.iter().map(|s| s.key).collect::<Vec<_>>(), "every picture is answered, in order");
        assert!(seen[0].1.is_err() && seen[2].1.is_err() && seen[3].1.is_err());
        assert_eq!(seen[1].1.as_ref().unwrap(), &jpeg());
    }
}
