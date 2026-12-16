use super::*;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use artcraft_launcher_core::platform::pick_asset;
use artcraft_launcher_core::protocol::InstallLocations;
use artcraft_launcher_core::{PackageKind, Platform};

use crate::http::Stop;
use crate::install::{self, Job};
use crate::paths::Paths;

#[test]
fn signed_catalog_native_install_and_reporting() {
    let scratch = tempfile::tempdir().unwrap();
    let root = if cfg!(windows) { scratch.path().to_path_buf() } else { std::fs::canonicalize(scratch.path()).unwrap() };
    let paths = Paths::under(&root);
    let curl = if cfg!(windows) { "curl.exe" } else { "curl" };
    let fetch = |url: &str| {
        let output = Command::new(curl).args(["-fsS", "--retry", "3", "--max-time", "40", url]).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        output.stdout
    };
    let catalog = "https://getartcraft.com/launcher-catalog.toml";
    let bytes = fetch(catalog);
    let signature = fetch(&format!("{catalog}.sig"));
    let cached = serde_json::json!({
        "catalog": String::from_utf8(bytes.clone()).unwrap(),
        "signature": String::from_utf8(signature.clone()).unwrap(),
    });
    crate::paths::write_atomic(&paths.feed_cache(), &serde_json::to_vec(&cached).unwrap()).unwrap();
    let feed = Feed::parse_signed_catalog(&bytes, &signature).unwrap();
    let platform = Platform::current().unwrap();
    let (app_id, kind) = if cfg!(target_os = "macos") {
        ("photocraft", PackageKind::Dmg)
    } else if cfg!(windows) {
        ("photocraft", PackageKind::Msi)
    } else {
        ("solidcraft", PackageKind::AppImage)
    };
    let app = CraftApp::by_id(app_id).unwrap();
    let release = stable_release(&feed, app, crate::now()).unwrap();
    let (asset, kind) = pick_asset(&release, &[app.id], platform, &[kind]).unwrap();
    let mut attempt = Attempt::for_signed_release(&paths, app, &release, asset).unwrap();
    let published_url = asset.url.clone();
    let events = Arc::new(Mutex::new(Vec::new()));
    let external = std::env::var("CATALOG_E2E_BRIDGE").ok();
    let listener = if let Some(endpoint) = external.as_deref() {
        assert!(endpoint.starts_with("http://127.0.0.1:"));
        attempt.url = attempt.url.replacen("https://craft.ing", endpoint, 1);
        None
    } else {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        attempt.url = attempt.url.replacen("https://craft.ing", &format!("http://{}", listener.local_addr().unwrap()), 1);
        let seen = Arc::clone(&events);
        let destination = published_url.clone();
        Some(std::thread::spawn(move || {
            for socket in listener.incoming().take(3) {
                let mut socket = socket.unwrap();
                socket.set_read_timeout(Some(Duration::from_secs(12))).unwrap();
                let mut reader = BufReader::new(&mut socket);
                let mut request = String::new();
                reader.read_line(&mut request).unwrap();
                let mut len = 0;
                let mut token = String::new();
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line.trim().is_empty() {
                        break;
                    }
                    let Some((key, value)) = line.split_once(':') else { continue };
                    if key.eq_ignore_ascii_case("content-length") {
                        len = value.trim().parse().unwrap();
                    } else if key.eq_ignore_ascii_case("x-craft-download-attempt") {
                        token = value.trim().into();
                    }
                }
                assert_eq!(token.len(), 32);
                let mut body = vec![0; len];
                reader.read_exact(&mut body).unwrap();
                if request.starts_with("GET ") {
                    seen.lock().unwrap().push(("started".to_string(), token));
                    write!(socket, "HTTP/1.1 307 Temporary Redirect\r\nLocation: {destination}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .unwrap();
                } else {
                    assert!(request.starts_with("POST "));
                    seen.lock().unwrap().push((String::from_utf8(body).unwrap(), token));
                    write!(socket, "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n").unwrap();
                }
            }
        }))
    };

    let folder = root.join("installed");
    std::fs::create_dir(&folder).unwrap();
    let locations = InstallLocations { root: Some(folder.to_str().unwrap().to_string()), ..Default::default() };
    let stop = Stop::default();
    let http = Http::new().unwrap();
    let mut last = String::new();
    let mut phase = |phase| {
        let message = format!("{phase:?}");
        if message.starts_with("Downloading") && last.starts_with("Downloading") {
            return;
        }
        eprintln!("{message}");
        last = message;
    };
    let mut job = Job {
        http: &http,
        paths: &paths,
        stop: &stop,
        phase: &mut phase,
        install_locations: &locations,
        replace: false,
        approved_path: None,
        downgrade: None,
        batch: None,
        place: None,
        put_back: None,
    };
    let result = install::install_at_with_tracking(app, &release, asset, kind, None, None, &mut job, None, Some(&mut attempt))
        .unwrap_or_else(|error| {
            if cfg!(windows) {
                let log = paths.downloads().join(&asset.name).with_extension("log");
                if let Ok(install_log) = std::fs::read_to_string(log) {
                    let lines: Vec<_> = install_log.lines().collect();
                    for (index, _) in lines.iter().enumerate().filter(|(_, line)| line.contains("Return value 3")).take(4) {
                        for line in &lines[index.saturating_sub(18)..=index] {
                            eprintln!("{line}");
                        }
                    }
                }
            }
            panic!("{error}");
        });
    if let Some(record) = result {
        assert!(record.path.exists() && record.path.starts_with(&root), "{:?}", record.path);
    } else {
        assert!(folder.join(app.name).read_dir().is_ok_and(|mut entries| entries.next().is_some()));
    }
    assert!(attempt.active, "the signed gateway did not accept the native download");
    attempt.installed(&http);
    if let Some(thread) = listener {
        thread.join().unwrap();
        assert_eq!(
            &*events.lock().unwrap(),
            &[
                ("started".to_string(), attempt.token.clone()),
                ("verified".to_string(), attempt.token.clone()),
                ("installed".to_string(), attempt.token.clone()),
            ]
        );
    }
    println!("Installed {app_id} {} from {} using {kind:?}", release.tag, asset.name);
}
