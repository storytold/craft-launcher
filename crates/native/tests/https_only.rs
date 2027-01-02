//! `Http::new` as the launcher gets it: this crate's own tests build it without the HTTPS rule.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;

use artcraft_launcher_native::http::{Http, Stop, is_unreachable};

#[test]
fn a_link_to_plain_http_is_refused_before_connecting() {
    // ureq applies the rule to each hop, redirects included. `.invalid` never resolves, so a
    // client that tried to connect would fail with a name error instead.
    let http = Http::new().unwrap();
    let link = "http://example.invalid/file?signature";
    let refusals = [
        http.get_api(link, None).map(drop),
        http.get_feed(link).map(drop).map_err(|e| e.why),
        http.get_text(link).map(drop),
        http.get_bytes(link, 100).map(drop),
        http.redirect_target(link).map(drop),
    ];
    for refusal in refusals {
        let why = refusal.unwrap_err();
        assert!(why.contains("led to plain HTTP at example.invalid"), "{why}");
        // The host did answer, so whoever asks several must not stop here.
        assert!(!is_unreachable(&why), "{why}");
        assert!(!why.contains("signature"), "{why}");
    }
    // A download fails at once instead of trying again until it pauses.
    let dir = tempfile::tempdir().unwrap();
    let result = http.download(link, &dir.path().join("file"), 10, "", &Stop::default(), &mut |_| {});
    assert_eq!(result.unwrap_err(), "the download led to plain HTTP at example.invalid, so it wasn't fetched");
}

/// `cargo xtask local serve` is plain HTTP on this computer.
#[test]
fn a_loopback_link_still_works() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let link = format!("http://{}/file", server.local_addr().unwrap());
    let answer = std::thread::spawn(move || {
        let (mut stream, _) = server.accept().unwrap();
        let mut request = BufReader::new(stream.try_clone().unwrap());
        let mut line = String::new();
        while request.read_line(&mut line).unwrap() > 0 && line != "\r\n" {
            line.clear();
        }
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").unwrap();
    });
    assert_eq!(Http::new().unwrap().get_text(&link).unwrap().as_deref(), Some("ok"));
    answer.join().unwrap();
}
