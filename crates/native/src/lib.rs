//! ArtCraft Launcher's desktop backend.
//!
//! [`NativeBackend`] runs every slow thing (HTTP, scanning disks, installers) on worker threads
//! and reports back through [`Event`](artcraft_launcher_core::protocol::Event)s, so the UI never
//! waits on it. Release information comes from a [`source::ReleaseSource`]: GitHub today, the
//! ArtCraft catalog API later.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

pub mod agents;
mod agents_access;
mod agents_workspace;
pub mod ai_connections;
pub mod ai_models;
pub mod backend;
pub mod cache_gate;
#[cfg(feature = "local-checkouts")]
mod checkout;
#[cfg(any(windows, test))]
mod claude_desktop;
pub mod desktop_entry;
pub mod detect;
mod download_counts;
pub mod downloads;
mod extension_cache;
pub mod feed_throttle;
pub mod flags;
mod format_switch;
mod github_budget;
pub mod hosted_catalog;
pub mod http;
pub mod install;
pub mod login;
pub mod manifest;
#[cfg(any(windows, test))]
mod msi_context;
mod nightly;
mod nightly_fs;
mod nightly_lookup;
mod nightly_profile;
mod nightly_signing;
mod nightly_transaction;
mod nightly_trust;
#[cfg(unix)]
mod nightly_unix;
#[cfg(any(windows, test))]
mod nightly_windows_fence;
#[cfg(all(test, windows))]
mod nightly_windows_mechanics_tests;
pub mod notices;
pub mod packages;
pub mod paths;
pub mod pins;
#[cfg(windows)]
pub mod portable;
pub mod process;
pub mod proxy;
pub mod queue;
pub mod relocate;
pub mod screenshots;
pub mod self_update;
pub mod shortcut_icons;
pub mod shortcut_lnk;
pub mod single_instance;
pub mod source;
pub mod storage;
pub mod winget;

pub use backend::NativeBackend;

/// Unix seconds now.
pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
