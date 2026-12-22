//! Runtime UI state that survives restarts (`state.json`): open tabs, recent
//! sessions, window size. Kept apart from settings because it changes often
//! and is not something the user edits.

use crate::core::workspace::WorkspaceSnapshot;
use crate::session::manager::SessionSort;
use crate::utils::fs::{read_optional, write_atomic};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::Path;
use uuid::Uuid;

pub const MAX_RECENT: usize = 15;
/// 2: `workspace` (tab order, hidden / pinned tabs, zoom, split) added;
/// `open_sessions` is still written for older versions.
pub const STATE_VERSION: u32 = 2;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PersistedState {
    pub version: u32,
    /// Session ids of the tabs open at shutdown, in order.
    pub open_sessions: Vec<Uuid>,
    /// The whole tab layout at shutdown (version 2). Absent in files written
    /// by older versions, which then restore from `open_sessions`.
    pub workspace: Option<WorkspaceSnapshot>,
    /// Most recent first.
    pub recent: Vec<Uuid>,
    pub sort: SessionSort,
    pub window: Option<[f32; 2]>,
}

impl PersistedState {
    /// State is non-critical: any problem silently yields defaults.
    pub fn load(path: &Path) -> Self {
        read_optional(path)
            .ok()
            .flatten()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        write_atomic(path, self.to_text()?.as_bytes())
    }

    /// The content of the state file.
    pub fn to_text(&self) -> Result<String> {
        let mut this = self.clone();
        this.version = STATE_VERSION;
        Ok(serde_json::to_string_pretty(&this)?)
    }

    pub fn push_recent(&mut self, id: Uuid) {
        self.recent.retain(|r| *r != id);
        self.recent.insert(0, id);
        self.recent.truncate(MAX_RECENT);
    }

    pub fn forget(&mut self, id: Uuid) {
        self.recent.retain(|r| *r != id);
        self.open_sessions.retain(|r| *r != id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_state_files_without_a_workspace_still_load() {
        let id = Uuid::new_v4();
        let json = format!(r#"{{"version":0,"open_sessions":["{id}"],"recent":[]}}"#);
        let s: PersistedState = serde_json::from_str(&json).unwrap();
        assert_eq!(s.open_sessions, vec![id]);
        assert!(s.workspace.is_none());
    }

    #[test]
    fn recent_is_bounded_and_deduplicated() {
        let mut s = PersistedState::default();
        let ids: Vec<Uuid> = (0..20).map(|_| Uuid::new_v4()).collect();
        for id in &ids {
            s.push_recent(*id);
        }
        s.push_recent(ids[19]);
        assert_eq!(s.recent.len(), MAX_RECENT);
        assert_eq!(s.recent[0], ids[19]);
        assert_eq!(s.recent.iter().filter(|r| **r == ids[19]).count(), 1);
    }
}
