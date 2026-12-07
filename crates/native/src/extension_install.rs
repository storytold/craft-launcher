//! Resolves install offers independently of the craft.ing discovery feed.

use crate::http::{Http, Stop};
use artcraft_launcher_core::extensions::{PackageAction, PackageApp, PackageOffer};
use craft_ext_core::id::AppId;
use craft_ext_core::index::{Index, IndexEntry, MAX_INDEX_BYTES};
use craft_ext_core::manifest::Kind;
use craft_ext_core::tier::{Policy, Tier};
use craft_ext_store::location::default_root;
use craft_ext_store::state::{Installed, Revocation, State};
use craft_ext_store::store::Store;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::path::Path;
use tough::{IntoVec, Limits, RepositoryLoader, TargetName, Transport, TransportError, TransportErrorKind, TransportStream};
use url::Url;

const BASE_URL: &str = "https://craft.ing/extension-catalogue/";
const ROOT: Option<&str> = option_env!("ARTCRAFT_EXTENSION_CATALOGUE_TUF_ROOT");
const TARGET: &str = "catalogue.json";

#[derive(Default, Deserialize, Serialize)]
struct TrustedVersions {
    root: u64,
    timestamp: u64,
    snapshot: u64,
    targets: u64,
    index: u64,
}

impl TrustedVersions {
    fn read(path: &Path) -> Result<Self, String> {
        let mut bytes = Vec::new();
        match File::open(path).and_then(|file| file.take(1025).read_to_end(&mut bytes)) {
            Ok(len) if len <= 1024 => serde_json::from_slice(&bytes).map_err(|_| "The saved extension catalogue versions are invalid.".into()),
            Ok(_) => Err("The saved extension catalogue versions are invalid.".into()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.to_string()),
        }
    }
}

pub(crate) fn available() -> bool {
    ROOT.is_some_and(|root| !root.is_empty())
}

#[derive(Clone)]
struct CatalogueTransport {
    http: Http,
    base: Url,
}

impl fmt::Debug for CatalogueTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CatalogueTransport").field("base", &self.base).finish_non_exhaustive()
    }
}

#[async_trait::async_trait]
impl Transport for CatalogueTransport {
    async fn fetch(&self, url: Url) -> Result<TransportStream, TransportError> {
        if !url.as_str().starts_with(self.base.as_str()) {
            return Err(TransportError::new(TransportErrorKind::UnsupportedUrlScheme, &url));
        }
        let bytes = self
            .http
            .extension_metadata_bytes(url.as_str(), MAX_INDEX_BYTES)
            .map_err(|error| TransportError::new_with_cause(TransportErrorKind::Other, &url, error))?
            .ok_or_else(|| TransportError::new(TransportErrorKind::FileNotFound, &url))?;
        Ok(Box::pin(futures_util::stream::iter([Ok(bytes.into())])))
    }
}

async fn load_index(root: &[u8], base: &Url, datastore: &Path, transport: impl Transport + 'static) -> Result<Index, String> {
    let version_path = datastore.join("trusted-versions.json");
    let previous = TrustedVersions::read(&version_path)?;
    let metadata = base.join("metadata/").map_err(|error| error.to_string())?;
    let targets = base.join("targets/").map_err(|error| error.to_string())?;
    let repository = RepositoryLoader::new(&root, metadata, targets)
        .transport(transport)
        .limits(Limits { max_root_updates: 32, ..Limits::default() })
        .datastore(datastore)
        .load()
        .await
        .map_err(|error| format!("Could not verify the extension catalogue: {error}"))?;
    let mut versions = TrustedVersions {
        root: repository.root().signed.version.get(),
        timestamp: repository.timestamp().signed.version.get(),
        snapshot: repository.snapshot().signed.version.get(),
        targets: repository.targets().signed.version.get(),
        index: previous.index,
    };
    if versions.root < previous.root
        || (versions.root == previous.root
            && (versions.timestamp < previous.timestamp || versions.snapshot < previous.snapshot || versions.targets < previous.targets))
    {
        return Err("The signed extension catalogue is older than the one this launcher has already seen.".into());
    }
    let target = TargetName::new(TARGET).map_err(|error| error.to_string())?;
    if !repository.targets().signed.targets.contains_key(&target) {
        return Err("The signed extension catalogue is missing.".into());
    }
    let bytes = repository
        .read_target(&target)
        .await
        .map_err(|error| error.to_string())?
        .ok_or("The signed extension catalogue is missing.")?
        .into_vec()
        .await
        .map_err(|error| format!("Could not verify the extension catalogue: {error}"))?;
    let mut index = Index::parse(&bytes, now(), previous.index).map_err(|error| error.to_string())?;
    // A download can outlast the timestamp role even when the target's own expiry is later.
    for expires in [
        repository.root().signed.expires,
        repository.timestamp().signed.expires,
        repository.snapshot().signed.expires,
        repository.targets().signed.expires,
    ] {
        index.expires_at = index.expires_at.min(u64::try_from(expires.as_second()).unwrap_or_default());
    }
    versions.index = index.version;
    let version_bytes = serde_json::to_vec(&versions).map_err(|error| error.to_string())?;
    crate::paths::write_atomic(&version_path, &version_bytes)?;
    Ok(index)
}

fn now() -> u64 {
    u64::try_from(crate::now()).unwrap_or_default()
}

pub(crate) fn run(http: Http, project: &str, action: PackageAction) -> Result<Option<PackageOffer>, String> {
    with_catalogue(&http, |store, index| apply(store, index, project, action, |entry| download(&http, entry)))
}

pub(crate) fn refresh_revocations(http: &Http) -> Result<(), String> {
    with_catalogue(http, |store, index| sync_revocations(store, index).map(|_| ()))
}

fn with_catalogue<T>(http: &Http, action: impl FnOnce(&Store, &Index) -> Result<T, String>) -> Result<T, String> {
    let root = ROOT.filter(|root| !root.is_empty()).ok_or("Extension installation is unavailable.")?;
    let base = Url::parse(BASE_URL).map_err(|error| error.to_string())?;
    let store = Store::at(default_root().map_err(|error| error.to_string())?);
    // Keep rollback state out of the launcher's Clear cache path. Catalogue clients share the
    // lock so they cannot refresh the same datastore or fetch the same archive concurrently.
    let datastore = store.root().join("catalogue");
    fs::create_dir_all(&datastore).map_err(|error| error.to_string())?;
    let lock = OpenOptions::new().write(true).create(true).truncate(false).open(datastore.join(".lock")).map_err(|error| error.to_string())?;
    lock.try_lock().map_err(|_| "Another ArtCraft window is checking extensions. Try again in a moment.")?;
    let runtime = tokio::runtime::Builder::new_current_thread().build().map_err(|error| error.to_string())?;
    let transport = CatalogueTransport { http: http.clone(), base: base.clone() };
    let index = runtime.block_on(load_index(root.as_bytes(), &base, &datastore, transport))?;
    action(&store, &index)
}

fn download(http: &Http, entry: &IndexEntry) -> Result<Vec<u8>, String> {
    let scratch = tempfile::tempdir().map_err(|error| error.to_string())?;
    let path = scratch.path().join("extension.zip");
    http.download(&entry.url, &path, entry.size, &entry.sha256, &Stop::default(), &mut |_| {})?;
    let mut bytes = Vec::new();
    File::open(path).and_then(|file| file.take(entry.size + 1).read_to_end(&mut bytes)).map_err(|error| error.to_string())?;
    Ok(bytes)
}

fn installed_release<'a>(state: &'a State, entry: &IndexEntry) -> Option<&'a Installed> {
    state.find(&entry.id).filter(|installed| installed.version == entry.version && installed.sha256 == entry.sha256 && !state.is_revoked(installed))
}

fn sync_revocations(store: &Store, index: &Index) -> Result<State, String> {
    let revocations: Vec<_> =
        index.revoked.iter().map(|entry| Revocation { id: entry.id.clone(), below: entry.below, sha256: entry.sha256.clone() }).collect();
    let state = store.state().map_err(|error| error.to_string())?;
    if state.revocations != revocations {
        store.set_revocations(revocations).map_err(|error| error.to_string())?;
        return store.state().map_err(|error| error.to_string());
    }
    Ok(state)
}

fn apply(
    store: &Store,
    index: &Index,
    project: &str,
    action: PackageAction,
    download: impl FnOnce(&IndexEntry) -> Result<Vec<u8>, String>,
) -> Result<Option<PackageOffer>, String> {
    let mut state = sync_revocations(store, index)?;
    let Some(entry) = index.pinned_for_hub_project(project, now(), &Policy::standard()).filter(|entry| {
        // The pilot handles first-party, declarative packages. The runtime/permission and
        // third-party gates are separate launch milestones.
        entry.tier == Tier::FirstParty && entry.url.starts_with("https://github.com/storytold/") && matches!(entry.kind, Kind::Theme | Kind::Resource)
    }) else {
        return match action {
            PackageAction::Inspect => Ok(None),
            _ => Err("This extension is no longer available from the signed catalogue.".into()),
        };
    };
    match action {
        PackageAction::Inspect => {}
        PackageAction::Install { sha256 } if sha256 == entry.sha256 => {
            if installed_release(&state, entry).is_none() {
                let bytes = download(entry)?;
                if index.expires_at <= now() {
                    return Err("The extension catalogue expired. Refresh the offer and try again.".into());
                }
                store.install_catalogue_zip(&bytes, entry).map_err(|error| error.to_string())?;
                state = store.state().map_err(|error| error.to_string())?;
            }
        }
        PackageAction::SetEnabled { sha256, app, enabled } if sha256 == entry.sha256 => {
            if installed_release(&state, entry).is_none() {
                return Err("Install this extension before enabling it for an app.".into());
            }
            let app = AppId::new(&app).map_err(|error| error.to_string())?;
            store.set_release_enabled(&app, &entry.id, &entry.sha256, enabled).map_err(|error| error.to_string())?;
            state = store.state().map_err(|error| error.to_string())?;
        }
        _ => return Err("The extension offer changed. Open it again to confirm the current release.".into()),
    }
    let installed = installed_release(&state, entry).is_some();
    Ok(Some(PackageOffer {
        name: entry.name.clone(),
        extension_id: entry.id.to_string(),
        version: entry.version.to_string(),
        kind: match entry.kind {
            Kind::Theme => "theme",
            Kind::Plugin => "plugin",
            Kind::Resource => "resource",
        }
        .into(),
        sha256: entry.sha256.clone(),
        size: entry.size,
        installed,
        apps: entry.apps.iter().map(|app| PackageApp { id: app.to_string(), enabled: installed && state.is_enabled(app, &entry.id) }).collect(),
    }))
}

#[cfg(test)]
mod tests;
