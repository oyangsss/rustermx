//! The saved-session store (`sessions.json`).
//!
//! File format (versioned, documented in `docs/FORMATS.md`):
//! ```json
//! { "format": "rustermx.sessions", "version": 1,
//!   "groups": ["Production", "Production/DB"],
//!   "sessions": [ { "id": "...", "name": "...", ... } ] }
//! ```
//! Loading is tolerant: each session entry is decoded on its own, so one
//! malformed entry does not lose the rest.

use crate::core::session::{
    group_is_within, normalize_group, now_unix, parent_group, CredentialState, Protocol,
    SecretKind, SessionConfig,
};
use crate::utils::fs::{quarantine, read_optional, write_atomic};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub const SESSIONS_FORMAT: &str = "rustermx.sessions";
pub const SESSIONS_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SessionSort {
    #[default]
    Name,
    Host,
    RecentlyUsed,
    Created,
}

impl SessionSort {
    pub const ALL: [SessionSort; 4] = [
        SessionSort::Name,
        SessionSort::Host,
        SessionSort::RecentlyUsed,
        SessionSort::Created,
    ];
    pub fn label(self) -> &'static str {
        match self {
            SessionSort::Name => "Name",
            SessionSort::Host => "Host",
            SessionSort::RecentlyUsed => "Recently used",
            SessionSort::Created => "Date created",
        }
    }
}

#[derive(Serialize)]
struct SessionFileOut<'a> {
    format: &'static str,
    version: u32,
    groups: Vec<&'a str>,
    sessions: &'a [SessionConfig],
}

#[derive(Debug, Default)]
pub struct SessionStore {
    sessions: Vec<SessionConfig>,
    /// Explicitly created groups (so empty groups survive restarts).
    groups: BTreeSet<String>,
    path: Option<PathBuf>,
    dirty: bool,
}

impl SessionStore {
    /// A store that is never written to disk (tests, previews).
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// Loads the store. Returns warnings to show the user (skipped entries,
    /// a quarantined corrupt file, ...). Never fails: worst case is empty.
    pub fn load(path: &Path) -> (Self, Vec<String>) {
        let mut store = Self {
            path: Some(path.to_path_buf()),
            ..Default::default()
        };
        let mut warnings = Vec::new();
        match read_optional(path) {
            Ok(None) => {}
            Ok(Some(text)) => match Self::parse(&text) {
                Ok((sessions, groups, skipped)) => {
                    store.sessions = sessions;
                    store.groups = groups;
                    if skipped > 0 {
                        warnings.push(format!(
                            "{skipped} saved session(s) could not be read and were skipped."
                        ));
                    }
                }
                Err(e) => {
                    let backup = quarantine(path);
                    warnings.push(format!(
                        "Saved sessions could not be loaded ({e:#}).{}",
                        backup
                            .map(|b| format!(" The file was kept as {}.", b.display()))
                            .unwrap_or_default()
                    ));
                }
            },
            Err(e) => warnings.push(format!("{e:#}")),
        }
        store.dedupe_ids();
        (store, warnings)
    }

    /// Parses file contents: `(sessions, groups, skipped_entries)`.
    pub fn parse(text: &str) -> Result<(Vec<SessionConfig>, BTreeSet<String>, usize)> {
        let root: Value = serde_json::from_str(text).context("invalid JSON")?;
        let (entries, groups) = match &root {
            // Tolerate a bare array of sessions.
            Value::Array(a) => (a.clone(), Vec::new()),
            Value::Object(o) => {
                if let Some(fmt) = o.get("format").and_then(Value::as_str) {
                    if !crate::is_format(fmt, SESSIONS_FORMAT) {
                        bail!("unexpected file format '{fmt}'");
                    }
                }
                let version = o.get("version").and_then(Value::as_u64).unwrap_or(1);
                if version > SESSIONS_VERSION as u64 {
                    bail!("file was written by a newer RustermX (format version {version})");
                }
                let entries = o
                    .get("sessions")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let groups = o
                    .get("groups")
                    .and_then(Value::as_array)
                    .map(|g| {
                        g.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                (entries, groups)
            }
            _ => bail!("expected a JSON object"),
        };
        let mut skipped = 0;
        let mut sessions = Vec::with_capacity(entries.len());
        for e in entries {
            match crate::core::session::session_from_value(e) {
                Ok(mut s) => {
                    s.group = normalize_group(&s.group);
                    sessions.push(s);
                }
                Err(err) => {
                    tracing::warn!("skipping unreadable session entry: {err}");
                    skipped += 1;
                }
            }
        }
        let groups = groups
            .iter()
            .map(|g| normalize_group(g))
            .filter(|g| !g.is_empty())
            .collect();
        Ok((sessions, groups, skipped))
    }

    pub fn to_json(&self) -> Result<String> {
        let out = SessionFileOut {
            format: SESSIONS_FORMAT,
            version: SESSIONS_VERSION,
            groups: self.groups.iter().map(String::as_str).collect(),
            sessions: &self.sessions,
        };
        Ok(serde_json::to_string_pretty(&out)?)
    }

    /// Writes to disk (no-op for in-memory stores) and clears the dirty flag.
    pub fn save(&mut self) -> Result<()> {
        if let Some(path) = &self.path {
            write_atomic(path, self.to_json()?.as_bytes())?;
        }
        self.dirty = false;
        Ok(())
    }

    /// The file and its new content, to be written elsewhere; clears the
    /// dirty flag. `None` for in-memory stores.
    pub fn take_unsaved(&mut self) -> Result<Option<(std::path::PathBuf, String)>> {
        self.dirty = false;
        match self.path.clone() {
            Some(path) => Ok(Some((path, self.to_json()?))),
            None => Ok(None),
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    fn touch(&mut self) {
        self.dirty = true;
    }

    fn dedupe_ids(&mut self) {
        let mut seen = std::collections::HashSet::new();
        for s in &mut self.sessions {
            if !seen.insert(s.id) {
                s.id = Uuid::new_v4();
                seen.insert(s.id);
                self.dirty = true;
            }
        }
    }

    // ----- queries ---------------------------------------------------------

    pub fn all(&self) -> &[SessionConfig] {
        &self.sessions
    }

    pub fn len(&self) -> usize {
        self.sessions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    pub fn get(&self, id: Uuid) -> Option<&SessionConfig> {
        self.sessions.iter().find(|s| s.id == id)
    }

    pub fn contains(&self, id: Uuid) -> bool {
        self.get(id).is_some()
    }

    pub fn explicit_groups(&self) -> impl Iterator<Item = &str> {
        self.groups.iter().map(String::as_str)
    }

    /// All group paths (explicit, used by sessions, and their ancestors).
    pub fn groups(&self) -> Vec<String> {
        let mut set: BTreeSet<String> = BTreeSet::new();
        let mut add = |g: &str| {
            let mut p = g.to_string();
            while !p.is_empty() {
                set.insert(p.clone());
                p = parent_group(&p);
            }
        };
        for g in &self.groups {
            add(g);
        }
        for s in &self.sessions {
            add(&s.group);
        }
        set.into_iter().collect()
    }

    /// Direct child groups of `parent` ("" = root), sorted by name.
    pub fn child_groups(&self, parent: &str) -> Vec<String> {
        self.groups()
            .into_iter()
            .filter(|g| parent_group(g) == parent)
            .collect()
    }

    /// Sessions directly inside `group`, sorted.
    pub fn sessions_in(&self, group: &str, sort: SessionSort) -> Vec<&SessionConfig> {
        let mut v: Vec<&SessionConfig> =
            self.sessions.iter().filter(|s| s.group == group).collect();
        sort_sessions(&mut v, sort);
        v
    }

    /// Number of sessions in `group` and its subgroups.
    pub fn count_within(&self, group: &str) -> usize {
        self.sessions
            .iter()
            .filter(|s| group_is_within(&s.group, group))
            .count()
    }

    pub fn favorites(&self, sort: SessionSort) -> Vec<&SessionConfig> {
        let mut v: Vec<&SessionConfig> = self.sessions.iter().filter(|s| s.favorite).collect();
        sort_sessions(&mut v, sort);
        v
    }

    pub fn search(&self, query: &str, sort: SessionSort) -> Vec<&SessionConfig> {
        let mut v: Vec<&SessionConfig> =
            self.sessions.iter().filter(|s| s.matches(query)).collect();
        sort_sessions(&mut v, sort);
        v
    }

    /// An existing session with the same protocol/host/port/user.
    pub fn find_duplicate(&self, candidate: &SessionConfig) -> Option<Uuid> {
        let key = candidate.identity_key();
        self.sessions
            .iter()
            .find(|s| s.id != candidate.id && s.identity_key() == key)
            .map(|s| s.id)
    }

    /// SSH sessions that can serve as jump host for `for_id`.
    pub fn jump_host_candidates(&self, for_id: Uuid) -> Vec<&SessionConfig> {
        let mut v: Vec<&SessionConfig> = self
            .sessions
            .iter()
            .filter(|s| s.id != for_id && s.protocol == Protocol::Ssh)
            .collect();
        sort_sessions(&mut v, SessionSort::Name);
        v
    }

    // ----- mutations -------------------------------------------------------

    /// Adds a session. A colliding id is replaced with a fresh one.
    pub fn add(&mut self, mut session: SessionConfig) -> Uuid {
        if self.contains(session.id) {
            session.id = Uuid::new_v4();
        }
        session.group = normalize_group(&session.group);
        let id = session.id;
        self.sessions.push(session);
        self.touch();
        id
    }

    /// Replaces the session with the same id. Returns `false` if missing.
    ///
    /// Which secrets are saved is owned by the credential store, not by the
    /// editor: it is kept from the stored session (a connection may have
    /// saved a password while the editor was open).
    pub fn update(&mut self, mut session: SessionConfig) -> bool {
        session.group = normalize_group(&session.group);
        match self.sessions.iter_mut().find(|s| s.id == session.id) {
            Some(slot) => {
                session.saved_secrets = slot.saved_secrets.clone();
                if session.saved_secrets.is_empty() {
                    if session.credential == CredentialState::Saved {
                        session.credential = CredentialState::NotStored;
                    }
                } else {
                    session.credential = CredentialState::Saved;
                }
                *slot = session;
                self.touch();
                true
            }
            None => false,
        }
    }

    pub fn remove(&mut self, id: Uuid) -> Option<SessionConfig> {
        let idx = self.sessions.iter().position(|s| s.id == id)?;
        let removed = self.sessions.remove(idx);
        for s in &mut self.sessions {
            if s.jump_host == Some(id) {
                s.jump_host = None;
            }
        }
        self.touch();
        Some(removed)
    }

    pub fn duplicate(&mut self, id: Uuid) -> Option<Uuid> {
        let src = self.get(id)?.clone();
        let base = format!("{} (copy)", src.name);
        let mut name = base.clone();
        let mut n = 2;
        while self.sessions.iter().any(|s| s.name == name) {
            name = format!("{base} {n}");
            n += 1;
        }
        let copy = SessionConfig {
            id: Uuid::new_v4(),
            name,
            favorite: false,
            created_at: now_unix(),
            // Secrets stay with the original: the copy asks when connecting.
            saved_secrets: Default::default(),
            credential: match src.credential {
                CredentialState::Saved => CredentialState::NotStored,
                c => c,
            },
            last_connected_at: None,
            ..src
        };
        Some(self.add(copy))
    }

    fn with_session(&mut self, id: Uuid, f: impl FnOnce(&mut SessionConfig)) -> bool {
        match self.sessions.iter_mut().find(|s| s.id == id) {
            Some(s) => {
                f(s);
                self.dirty = true;
                true
            }
            None => false,
        }
    }

    pub fn rename(&mut self, id: Uuid, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty() {
            return false;
        }
        self.with_session(id, |s| s.name = name.to_string())
    }

    /// Records that a secret of the session was saved to or removed from the
    /// credential store.
    pub fn set_secret_saved(&mut self, id: Uuid, kind: SecretKind, saved: bool) -> bool {
        self.with_session(id, |s| s.set_secret_saved(kind, saved))
    }

    pub fn toggle_favorite(&mut self, id: Uuid) -> bool {
        self.with_session(id, |s| s.favorite = !s.favorite)
    }

    pub fn set_group(&mut self, id: Uuid, group: &str) -> bool {
        let g = normalize_group(group);
        self.with_session(id, |s| s.group = g)
    }

    /// Marks a session as needing its credentials typed again.
    pub fn with_requires_input(&mut self, id: Uuid) -> bool {
        self.with_session(id, |s| s.credential = CredentialState::RequiresInput)
    }

    pub fn mark_connected(&mut self, id: Uuid) -> bool {
        let now = now_unix();
        self.with_session(id, |s| s.last_connected_at = Some(now))
    }

    /// Creates an (initially empty) group. Returns the normalised path.
    pub fn add_group(&mut self, path: &str) -> Option<String> {
        let p = normalize_group(path);
        if p.is_empty() {
            return None;
        }
        if self.groups.insert(p.clone()) {
            self.touch();
        }
        Some(p)
    }

    /// Renames/moves a group and everything below it.
    pub fn rename_group(&mut self, old: &str, new: &str) -> bool {
        let old = normalize_group(old);
        let new = normalize_group(new);
        if old.is_empty() || new.is_empty() || old == new || group_is_within(&new, &old) {
            return false;
        }
        let remap = |g: &str| -> Option<String> {
            group_is_within(g, &old).then(|| format!("{new}{}", &g[old.len()..]))
        };
        for s in &mut self.sessions {
            if let Some(g) = remap(&s.group) {
                s.group = g;
            }
        }
        self.groups = self
            .groups
            .iter()
            .map(|g| remap(g).unwrap_or_else(|| g.clone()))
            .collect();
        self.groups.insert(new);
        self.touch();
        true
    }

    /// Dissolves a group: its sessions and subgroups move up one level.
    pub fn delete_group(&mut self, path: &str) -> bool {
        let path = normalize_group(path);
        if path.is_empty() {
            return false;
        }
        let parent = parent_group(&path);
        let lift = |g: &str| -> Option<String> {
            if !group_is_within(g, &path) {
                return None;
            }
            let rest = g[path.len()..].trim_start_matches('/');
            Some(normalize_group(&format!("{parent}/{rest}")))
        };
        for s in &mut self.sessions {
            if let Some(g) = lift(&s.group) {
                s.group = g;
            }
        }
        self.groups = self
            .groups
            .iter()
            .filter(|g| **g != path)
            .map(|g| lift(g).unwrap_or_else(|| g.clone()))
            .filter(|g| !g.is_empty())
            .collect();
        self.touch();
        true
    }
}

pub fn sort_sessions(v: &mut [&SessionConfig], sort: SessionSort) {
    match sort {
        SessionSort::Name => v.sort_by_key(|s| s.name.to_lowercase()),
        SessionSort::Host => v.sort_by_key(|s| (s.host.to_lowercase(), s.port)),
        SessionSort::RecentlyUsed => {
            v.sort_by_key(|s| std::cmp::Reverse(s.last_connected_at.unwrap_or(0)))
        }
        SessionSort::Created => v.sort_by_key(|s| s.created_at),
    }
}
