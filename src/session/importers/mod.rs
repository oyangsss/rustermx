//! Importers for session files written by other applications.
//!
//! Every importer turns a foreign file into [`SessionConfig`] values plus a
//! per-record review state. Nothing is written to the session store until the
//! user confirms the preview; the confirmed sessions then go through the same
//! [`crate::session::exporter::apply_import`] path as RustermX backups.
//!
//! [`SessionConfig`]: crate::core::session::SessionConfig

pub mod json;
pub mod mobaxterm;
pub mod ssh_config;
pub mod termius;
pub mod windterm;

use serde_json::Value;

/// What a session file turned out to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceFormat {
    /// A RustermX backup (`"format": "rustermx.export"`).
    RustermX,
    /// A WindTerm `user.sessions` file or a JSON array of WindTerm sessions.
    WindTerm,
    Unknown,
}

/// Looks at parsed JSON and decides which importer understands it.
pub fn detect(root: &Value) -> SourceFormat {
    let format = root.get("format").and_then(Value::as_str);
    if format.is_some_and(|f| crate::is_format(f, crate::session::exporter::EXPORT_FORMAT)) {
        return SourceFormat::RustermX;
    }
    if windterm::looks_like_windterm(root) {
        return SourceFormat::WindTerm;
    }
    SourceFormat::Unknown
}
