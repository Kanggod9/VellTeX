//! VellTeX agent interface.
//!
//! ```text
//!  agent (Claude Code, Codex, Cursor, Gemini CLI, scripts…)
//!     │ MCP over stdio          │ shell                     │ any HTTP client
//!     ▼                         ▼                           │
//!  `velltex mcp`            `velltex agent call …`          │
//!     └──────────────┬──────────┘                           │
//!                    ▼  HTTP on 127.0.0.1, bearer token (discovery file)
//!            relay inside the running VellTeX app  ◄────────┘
//!                    │ Tauri event `agent-request` / command `agent_respond`
//!                    ▼
//!            agent/webview/handlers.ts — performs the action through the same editor
//!            buffers, compile pipeline and views the user works with.
//! ```
//!
//! The tool catalogue (`agent/protocol/tools.json`) is shared by all layers.

pub mod cli;
pub mod client;
pub mod configs;
pub mod discovery;
pub mod http;
pub mod mcp;
pub mod relay;
pub mod release;
pub mod tools;

static IS_RELEASE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Mark this process as an installed release (not a development build); its discovery file says so,
/// and agents prefer it.
pub fn set_release(release: bool) {
    IS_RELEASE.store(release, std::sync::atomic::Ordering::Relaxed);
}

pub fn is_release() -> bool {
    IS_RELEASE.load(std::sync::atomic::Ordering::Relaxed)
}

static APP_VERSION: once_cell::sync::OnceCell<&'static str> = once_cell::sync::OnceCell::new();

/// Set the VellTeX version reported to agents (call first thing in `main`).
pub fn set_app_version(v: &'static str) {
    let _ = APP_VERSION.set(v);
}

/// The VellTeX version reported to agents.
pub fn app_version() -> &'static str {
    APP_VERSION.get().copied().unwrap_or(env!("CARGO_PKG_VERSION"))
}
