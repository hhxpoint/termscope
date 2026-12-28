//! TermScope daemon: background sampling loop plus the local HTTP/WebSocket API.
//!
//! The daemon is deliberately GUI-agnostic: the CLI, the future desktop shell
//! and AI agents all consume the same JSON API.

pub mod api;
pub mod collector;
pub mod workspaces;

pub use api::{router, serve, AppState};
pub use collector::{spawn_collector, CollectorConfig, CollectorHandle};

/// Generates a random 32-hex-char bearer token for the local API.
pub fn generate_token() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}
