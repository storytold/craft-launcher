//! What Settings > AI connections shows: the connections saved in craft-ai's shared store, and
//! the apps that chose one of their own.
//!
//! Invariants: plain facts only, in the form to show. No secret and no secret locator is ever
//! carried here; `has_key` says only that a key is saved for the connection.

/// The saved connections, and which app uses which.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AiConnections {
    pub connections: Vec<AiConnection>,
    /// The apps with a connection of their own. Every other app uses the default connection.
    pub apps: Vec<AiAppUse>,
}

/// One saved connection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AiConnection {
    pub name: String,
    /// The adapter that talks to it, such as `openai` or `comfyui`.
    pub provider: String,
    /// `host[:port]` of its server, when it has one. Never a path, query or user name.
    pub endpoint: Option<String>,
    /// Nothing leaves this computer.
    pub local: bool,
    pub has_key: bool,
    pub enabled: bool,
    /// A default choice names it, so apps without a choice of their own use it.
    pub default: bool,
}

/// The connections one app chose for itself, by name, in the order it uses them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AiAppUse {
    /// The app's id, such as `photocraft`.
    pub app: String,
    pub connections: Vec<String>,
}
