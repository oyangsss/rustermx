//! Saved sessions: storage, grouping, search and the RustermX backup format.
//!
//! Importers for third-party formats (WindTerm in Phase 5, OpenSSH config /
//! PuTTY later) live next to these modules and produce `SessionConfig`
//! values that go through the same [`manager::SessionStore`] API.

pub mod exporter;
pub mod importers;
pub mod manager;
