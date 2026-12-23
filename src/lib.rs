//! RustermX — a lightweight, native SSH / SFTP / FTP desktop client.
//!
//! The crate is split into a library (everything testable without a window)
//! and a thin binary (`main.rs`) that only boots the UI.
//!
//! Module map (see `docs/ARCHITECTURE.md` for the full design):
//! - [`core`]     — domain models: sessions, settings, workspace tabs, events.
//! - [`session`]  — saved-session storage, export/backup format.
//! - [`ssh`]      — SSH engine: connections, authentication, host keys, proxies.
//! - [`terminal`] — terminal emulator, input encoding, local shell.
//! - [`themes`]   — terminal colour palettes, presets, custom themes.
//! - [`ui`]       — egui views, dialogs and styling.
//! - [`utils`]    — filesystem helpers, app paths, process statistics.
//! - [`app`]      — the `eframe::App` that ties everything together.

pub mod app;
pub mod connections;
pub mod core;
pub mod ftp;
pub mod security;
pub mod session;
pub mod sftp;
pub mod ssh;
pub mod terminal;
pub mod themes;
pub mod ui;
pub mod utils;
pub mod workspace_ops;

/// When `main` started (for the startup time in Diagnostics).
pub static STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// Human-readable application name.
pub const APP_NAME: &str = "RustermX";
/// The name until version 0.1: its settings, files and saved passwords are
/// still found (see `utils::paths`, `security::os_store`, [`is_format`]).
pub const OLD_NAME: &str = "NexTerm";
/// Version taken from `Cargo.toml`.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
/// Development milestone of this build, shown in About / Welcome.
pub const BUILD_MILESTONE: &str = "Phase 8 — Release packaging";

/// Is `found` the file format `format` (`rustermx.…`), also as files written
/// under the old name call it?
pub fn is_format(found: &str, format: &str) -> bool {
    let kind = |s: &str| {
        s.split_once('.')
            .map(|(app, k)| (app.to_string(), k.to_string()))
    };
    match (kind(found), kind(format)) {
        (Some((app, a)), Some((own, b))) => {
            a == b && (app == own || app == OLD_NAME.to_lowercase())
        }
        _ => false,
    }
}
