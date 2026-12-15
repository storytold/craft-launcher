use super::*;
use craft_ext_store::reader::Reader;
use ed25519_dalek::{Signer, SigningKey};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::cell::Cell;
use std::io::{Cursor, Write};
use tough::FilesystemTransport;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

const PROJECT: &str = "project_0123456789abcdefghjkmnpqrs";
const EXTENSION: &str = "org.storytold.sample-swatches";
const FUTURE: &str = "2090-01-01T00:00:00Z";

fn archive() -> Vec<u8> {
    let colors = b"#abc123\n#243456\n";
    let manifest = json!({
        "schema": 1, "id": EXTENSION, "version": "1.0.0", "kind": "resource", "name": "Sample swatches",
        "compat": {"photocraft": {}, "figcraft": {}}, "publisher": {"name": "ArtCraft"},
        "files": [{"path": "swatches.txt", "size": colors.len(), "sha256": format!("{:x}", Sha256::digest(colors))}]
    });
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file("craft-extension.json", SimpleFileOptions::default()).unwrap();
    zip.write_all(&serde_json::to_vec(&manifest).unwrap()).unwrap();
    zip.start_file("swatches.txt", SimpleFileOptions::default()).unwrap();
    zip.write_all(colors).unwrap();
    zip.finish().unwrap().into_inner()
}

fn candidate(archive: &[u8], version: u64) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "schema": 1, "version": version, "expires_at": now() + 3600,
        "entries": [{
            "id": EXTENSION, "version": "1.0.0", "name": "Sample swatches", "kind": "resource", "tier": "first-party",
            "url": "https://github.com/storytold/example/releases/download/v1/swatches.zip",
            "size": archive.len(), "sha256": format!("{:x}", Sha256::digest(archive)),
            "apps": ["photocraft", "figcraft"], "hub_project_id": PROJECT
        }]
    }))
    .unwrap()
}

fn canonical(value: &Value) -> Vec<u8> {
    let mut bytes = Vec::new();
    value.serialize(&mut serde_json::Serializer::with_formatter(&mut bytes, olpc_cjson::CanonicalFormatter::new())).unwrap();
    bytes
}

fn signed(value: Value, key: &SigningKey, id: &str) -> Vec<u8> {
    let signature = key.sign(&canonical(&value));
    let hex = |bytes: &[u8]| bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    serde_json::to_vec(&json!({"signed": value, "signatures": [{"keyid": id, "sig": hex(&signature.to_bytes())}]})).unwrap()
}

fn pin(bytes: &[u8]) -> Value {
    json!({"length": bytes.len(), "hashes": {"sha256": format!("{:x}", Sha256::digest(bytes))}})
}

// Original fixture generated here from an ephemeral test-only signing arrangement. The production
// launcher has no access to this root or this key.
fn publish(base: &Path, catalogue: &[u8], version: u64, expires: &str) -> Vec<u8> {
    let secret = SigningKey::from_bytes(&[38; 32]);
    let public: String = secret.verifying_key().to_bytes().iter().map(|b| format!("{b:02x}")).collect();
    let key = json!({"keytype": "ed25519", "scheme": "ed25519", "keyval": {"public": public}});
    let key_id = format!("{:x}", Sha256::digest(canonical(&key)));
    let role = json!({"keyids": [&key_id], "threshold": 1});
    let root = signed(
        json!({
            "_type": "root", "version": 1, "spec_version": "1.0.0", "expires": FUTURE,
            "consistent_snapshot": false, "keys": {&key_id: key},
            "roles": {"root": role, "targets": role, "snapshot": role, "timestamp": role}
        }),
        &secret,
        &key_id,
    );
    let targets = signed(
        json!({
            "_type": "targets", "version": version, "spec_version": "1.0.0", "expires": FUTURE,
            "targets": {TARGET: pin(catalogue)}
        }),
        &secret,
        &key_id,
    );
    let mut targets_pin = pin(&targets);
    targets_pin["version"] = json!(version);
    let snapshot = signed(
        json!({
            "_type": "snapshot", "version": version, "spec_version": "1.0.0", "expires": FUTURE,
            "meta": {"targets.json": targets_pin}
        }),
        &secret,
        &key_id,
    );
    let mut snapshot_pin = pin(&snapshot);
    snapshot_pin["version"] = json!(version);
    let timestamp = signed(
        json!({
            "_type": "timestamp", "version": version, "spec_version": "1.0.0", "expires": expires,
            "meta": {"snapshot.json": snapshot_pin}
        }),
        &secret,
        &key_id,
    );
    fs::create_dir_all(base.join("metadata")).unwrap();
    fs::create_dir_all(base.join("targets")).unwrap();
    fs::write(base.join("metadata/targets.json"), targets).unwrap();
    fs::write(base.join("metadata/snapshot.json"), snapshot).unwrap();
    fs::write(base.join("metadata/timestamp.json"), timestamp).unwrap();
    fs::write(base.join("targets").join(TARGET), catalogue).unwrap();
    root
}

#[test]
fn signed_hub_release_downloads_once_and_two_apps_enable_it() {
    let tmp = tempfile::tempdir().unwrap();
    let repository = tmp.path().join("repository");
    let archive = archive();
    let root = publish(&repository, &candidate(&archive, 1), 1, FUTURE);
    let url = Url::from_directory_path(&repository).unwrap();
    let datastore = tmp.path().join("tuf");
    fs::create_dir(&datastore).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let index = runtime.block_on(load_index(&root, &url, &datastore, FilesystemTransport)).unwrap();
    let store = Store::at(tmp.path().join("shared"));
    let downloads = Cell::new(0);
    let fetch = |_: &IndexEntry| {
        downloads.set(downloads.get() + 1);
        Ok(archive.clone())
    };
    let offer = apply(&store, &index, PROJECT, PackageAction::Inspect, fetch).unwrap().unwrap();
    assert!(!offer.installed);
    let install = || PackageAction::Install { sha256: offer.sha256.clone() };
    apply(&store, &index, PROJECT, install(), fetch).unwrap();
    apply(&store, &index, PROJECT, install(), fetch).unwrap();
    let reader = Reader::open(store.root());
    let photo = AppId::new("photocraft").unwrap();
    let fig = AppId::new("figcraft").unwrap();
    let enable = |app: &AppId| PackageAction::SetEnabled { sha256: offer.sha256.clone(), app: app.to_string(), enabled: true };
    assert!(reader.installed_for(&photo, Kind::Resource).is_empty());
    apply(&store, &index, PROJECT, enable(&photo), fetch).unwrap();
    assert!(reader.installed_for(&fig, Kind::Resource).is_empty());
    apply(&store, &index, PROJECT, enable(&fig), fetch).unwrap();
    let photo_packages = reader.installed_for(&photo, Kind::Resource);
    assert_eq!(photo_packages.len(), 1);
    assert_eq!(reader.installed_for(&fig, Kind::Resource), photo_packages);
    assert_eq!(downloads.get(), 1);
}

#[test]
fn changed_expired_and_rolled_back_catalogues_are_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let repository = tmp.path().join("repository");
    let url = Url::from_directory_path(&repository).unwrap();
    let datastore = tmp.path().join("tuf");
    fs::create_dir(&datastore).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let archive = archive();
    let catalogue = candidate(&archive, 2);
    let root = publish(&repository, &catalogue, 2, FUTURE);
    let load = || runtime.block_on(load_index(&root, &url, &datastore, FilesystemTransport));
    assert!(load().is_ok());

    fs::write(repository.join("targets").join(TARGET), candidate(&archive, 1)).unwrap();
    assert!(load().is_err());
    publish(&repository, &candidate(&archive, 1), 1, FUTURE);
    assert!(load().is_err());
    publish(&repository, &catalogue, 3, "2025-01-01T00:00:00Z");
    assert!(load().is_err());
}
