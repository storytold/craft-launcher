//! The saved AI connections, for Settings > AI connections.
//!
//! Invariants: read only, like [`crate::ai_models`]. The launcher MUST NOT write the store, read
//! a key, or contact a connection from here. It reports what the store says, so it never claims a
//! connection is reachable.

use artcraft_launcher_core::ai_connections::{AiAppUse, AiConnection, AiConnections};
use craft_ai_core::endpoint::Endpoint;
use craft_ai_core::{Locality, StoreFile};

/// `host[:port]` of an endpoint, without its path or query. `None` when it does not parse.
fn host_of(endpoint: &str) -> Option<String> {
    let endpoint = Endpoint::parse(endpoint).ok()?;
    Some(match endpoint.port {
        Some(port) => format!("{}:{port}", endpoint.host),
        None => endpoint.host,
    })
}

fn from_store(store: &StoreFile) -> AiConnections {
    let connections = store
        .connections
        .iter()
        .map(|c| AiConnection {
            name: c.label.clone(),
            provider: c.provider.clone(),
            endpoint: c.endpoint.as_deref().and_then(host_of),
            local: c.locality == Locality::Local,
            has_key: c.auth.secret_ref().is_some(),
            enabled: c.enabled,
            default: store.defaults.iter().any(|binding| binding.connection == c.id),
        })
        .collect();
    let apps = store
        .apps
        .iter()
        .filter_map(|(app, settings)| {
            let mut names: Vec<String> = Vec::new();
            for binding in &settings.overrides {
                // A choice that names a connection since removed has nothing to show.
                if let Some(c) = store.connections.iter().find(|c| c.id == binding.connection)
                    && !names.contains(&c.label)
                {
                    names.push(c.label.clone());
                }
            }
            (!names.is_empty()).then(|| AiAppUse { app: app.as_str().to_owned(), connections: names })
        })
        .collect();
    AiConnections { connections, apps }
}

/// What the shared store holds now. Empty when no app has saved a connection yet, or the store
/// cannot be read (a newer format, a broken file).
pub fn read() -> AiConnections {
    crate::ai_models::read_store().map(|store| from_store(&store)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use craft_ai_core::store::AppSettings;
    use craft_ai_core::{AppId, Auth, Billing, Binding, Connection, ConnectionId, ModelId, RoleId, SecretRef};

    use super::*;

    fn connection(id: &str, endpoint: Option<&str>, auth: Auth) -> Connection {
        Connection {
            id: ConnectionId::new(id).unwrap(),
            label: id.to_uppercase(),
            provider: "http".into(),
            endpoint: endpoint.map(str::to_owned),
            locality: if endpoint.is_some_and(|e| e.contains("localhost")) { Locality::Local } else { Locality::Remote },
            auth,
            billing: Billing::Unknown,
            models: Vec::new(),
            enabled: true,
            key_header: None,
        }
    }

    fn binding(role: &str, connection: &str) -> Binding {
        Binding { role: RoleId::new(role).unwrap(), connection: ConnectionId::new(connection).unwrap(), model: ModelId::new("m").unwrap() }
    }

    #[test]
    fn a_connection_shows_its_host_only_and_never_its_key() {
        let key = Auth::ApiKey { secret: SecretRef::new("locator-1").unwrap() };
        let store = StoreFile {
            connections: vec![
                connection("hosted", Some("https://api.example.com/v1/secret-path?token=abc"), key),
                connection("comfy", Some("http://localhost:8188/prompt"), Auth::None),
            ],
            defaults: vec![binding("draw", "hosted")],
            ..StoreFile::default()
        };
        let shown = from_store(&store);
        let (hosted, comfy) = (&shown.connections[0], &shown.connections[1]);
        assert_eq!(hosted.endpoint.as_deref(), Some("api.example.com"));
        assert!(hosted.has_key && hosted.default && !hosted.local);
        assert_eq!(comfy.endpoint.as_deref(), Some("localhost:8188"));
        assert!(!comfy.has_key && !comfy.default && comfy.local);
        assert!(!format!("{shown:?}").contains("locator-1"), "the key's locator stays in the store");
    }

    #[test]
    fn an_app_is_listed_with_each_connection_it_chose_once() {
        let mut store = StoreFile { connections: vec![connection("a", None, Auth::None), connection("b", None, Auth::None)], ..StoreFile::default() };
        let overrides = vec![binding("draw", "b"), binding("write", "b"), binding("cut", "a"), binding("old", "removed")];
        store.apps.insert(AppId::new("photocraft").unwrap(), AppSettings { overrides });
        store.apps.insert(AppId::new("wordcraft").unwrap(), AppSettings::default());
        let shown = from_store(&store);
        assert_eq!(shown.apps, vec![AiAppUse { app: "photocraft".into(), connections: vec!["B".into(), "A".into()] }]);
    }
}
