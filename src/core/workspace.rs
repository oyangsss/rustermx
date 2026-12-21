//! Tab and split-view model of the main work area.
//!
//! Pure data: the UI renders it, the app mutates it through actions. Live
//! terminals, file managers and connections are kept by the app keyed by
//! [`Tab::id`], which never changes while the tab exists — reordering,
//! pinning, hiding, renaming or moving a tab between split panes only changes
//! this model, never the connection behind it.
//!
//! Identifiers:
//! * **tab id** (`u64`) — one per tab, the key of its terminal / connection;
//! * **session id** (`Uuid`) — the saved session a tab was opened from. Several
//!   tabs may show the same session; each has its own connection.
//!
//! A *hidden* tab is still open (its connection, scrollback and file manager
//! stay alive); it is only left out of the tab strip, of tab navigation and
//! of the split panes.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

/// Closed tabs remembered for "Reopen closed tab".
pub const MAX_CLOSED: usize = 20;
/// Smallest share of the work area a split pane may get.
pub const MIN_SPLIT_RATIO: f32 = 0.15;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type", content = "session")]
pub enum TabKind {
    Welcome,
    /// The "new tab" landing page: no connection, no session.
    NewTab,
    Session(Uuid),
    /// A local shell, not tied to a saved session.
    LocalShell,
    Settings,
    Themes,
}

impl TabKind {
    /// Singleton tabs are focused instead of opened twice.
    pub fn is_singleton(&self) -> bool {
        matches!(self, TabKind::Welcome | TabKind::Settings | TabKind::Themes)
    }

    /// Tabs that run a terminal / connection and can be duplicated.
    pub fn is_connection(&self) -> bool {
        matches!(self, TabKind::Session(_) | TabKind::LocalShell)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SplitDir {
    /// Panes side by side.
    Vertical,
    /// Panes stacked.
    Horizontal,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tab {
    pub id: u64,
    pub kind: TabKind,
    /// Per-tab terminal theme override (highest precedence).
    pub theme_override: Option<String>,
    /// Name given by the user ("Rename tab"); `None` shows the session name.
    pub title: Option<String>,
    /// Pinned tabs stay at the start of the strip and survive "close others".
    pub pinned: bool,
    /// When the tab was hidden; `None` = shown in the tab strip.
    pub hidden_at: Option<SystemTime>,
    /// Per-tab terminal font size (zoom); `None` = the default size.
    pub font_size: Option<f32>,
}

impl Tab {
    fn new(id: u64, kind: TabKind) -> Self {
        Self {
            id,
            kind,
            theme_override: None,
            title: None,
            pinned: false,
            hidden_at: None,
            font_size: None,
        }
    }

    pub fn is_hidden(&self) -> bool {
        self.hidden_at.is_some()
    }
}

/// Two panes showing two different tabs. The *focused* pane always shows the
/// active tab; `other` is the tab in the second pane.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Split {
    pub dir: SplitDir,
    /// Tab id shown in the pane that does not have focus.
    pub other: u64,
    /// Whether the focused pane is the second one (right / bottom).
    pub focus_second: bool,
    /// Share of the area taken by the first pane (left / top).
    pub ratio: f32,
    /// Only the focused pane is shown; the split comes back on restore.
    pub maximized: bool,
}

/// A tab that was closed, for "Reopen closed tab".
#[derive(Debug, Clone, PartialEq)]
pub struct ClosedTab {
    pub kind: TabKind,
    pub title: Option<String>,
    pub theme_override: Option<String>,
    pub font_size: Option<f32>,
    /// Position it had, so it comes back in the same place.
    pub index: usize,
}

#[derive(Debug, Default)]
pub struct Workspace {
    tabs: Vec<Tab>,
    active: usize,
    next_id: u64,
    split: Option<Split>,
    closed: VecDeque<ClosedTab>,
}

impl Workspace {
    // ----- queries ----------------------------------------------------------

    /// Every open tab, hidden ones included, in strip order.
    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    /// Tabs shown in the strip, with their index in [`tabs`](Self::tabs).
    pub fn visible(&self) -> impl Iterator<Item = (usize, &Tab)> {
        self.tabs.iter().enumerate().filter(|(_, t)| !t.is_hidden())
    }

    pub fn hidden(&self) -> impl Iterator<Item = &Tab> {
        self.tabs.iter().filter(|t| t.is_hidden())
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn visible_count(&self) -> usize {
        self.visible().count()
    }

    /// The focused tab, if a visible one exists.
    pub fn active(&self) -> Option<&Tab> {
        self.tabs.get(self.active).filter(|t| !t.is_hidden())
    }

    pub fn active_id(&self) -> Option<u64> {
        self.active().map(|t| t.id)
    }

    pub fn get(&self, id: u64) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == id)
    }

    pub fn tab_mut_by_id(&mut self, id: u64) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    pub fn split(&self) -> Option<Split> {
        self.split
    }

    /// The tabs of the two panes, first (left / top) then second, when the
    /// split is shown (not maximized).
    pub fn panes(&self) -> Option<(u64, u64)> {
        let s = self.split.filter(|s| !s.maximized)?;
        let active = self.active_id()?;
        Some(if s.focus_second {
            (s.other, active)
        } else {
            (active, s.other)
        })
    }

    pub fn closed(&self) -> &VecDeque<ClosedTab> {
        &self.closed
    }

    /// Saved sessions shown by open tabs (hidden included), in order.
    /// A hash of everything [`snapshot`](Self::snapshot) stores, to notice
    /// changes without building a snapshot every frame.
    pub fn fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for t in &self.tabs {
            t.id.hash(&mut h);
            t.kind.hash(&mut h);
            t.title.hash(&mut h);
            t.pinned.hash(&mut h);
            t.hidden_at.map(unix_secs).hash(&mut h);
            t.font_size.map(f32::to_bits).hash(&mut h);
            t.theme_override.hash(&mut h);
        }
        self.active.hash(&mut h);
        if let Some(s) = self.split {
            (
                s.dir as u8,
                s.other,
                s.focus_second,
                s.ratio.to_bits(),
                s.maximized,
            )
                .hash(&mut h);
        }
        h.finish()
    }

    pub fn session_ids(&self) -> Vec<Uuid> {
        self.tabs
            .iter()
            .filter_map(|t| match t.kind {
                TabKind::Session(id) => Some(id),
                _ => None,
            })
            .collect()
    }

    // ----- opening ------------------------------------------------------------

    /// Opens a tab, focusing an existing one for singleton kinds.
    pub fn open(&mut self, kind: TabKind) -> u64 {
        if kind.is_singleton() {
            if let Some(i) = self.tabs.iter().position(|t| t.kind == kind) {
                self.activate(self.tabs[i].id);
                return self.tabs[i].id;
            }
        }
        self.push(kind)
    }

    /// Always appends a new tab and focuses it. Returns its id.
    pub fn push(&mut self, kind: TabKind) -> u64 {
        let id = self.insert(self.tabs.len(), kind);
        self.activate(id);
        id
    }

    /// A new, empty tab (the landing page). Never connects anything.
    pub fn new_tab(&mut self) -> u64 {
        self.push(TabKind::NewTab)
    }

    fn insert(&mut self, index: usize, kind: TabKind) -> u64 {
        self.next_id += 1;
        let index = index.clamp(self.pinned_count(), self.tabs.len());
        if index <= self.active && !self.tabs.is_empty() {
            self.active += 1;
        }
        self.tabs.insert(index, Tab::new(self.next_id, kind));
        self.next_id
    }

    /// Changes what a tab shows (the landing page becoming a session or a
    /// local shell). The tab keeps its id and position.
    pub fn replace_kind(&mut self, id: u64, kind: TabKind) -> bool {
        match self.tab_mut_by_id(id) {
            Some(t) if !t.kind.is_connection() => {
                t.kind = kind;
                true
            }
            _ => false,
        }
    }

    /// Opens a second tab with the same session (or a new local shell) right
    /// after `id`. The copy gets its own connection: nothing is shared.
    pub fn duplicate(&mut self, id: u64) -> Option<u64> {
        let i = self.index_of(id)?;
        let src = self.tabs[i].clone();
        if !src.kind.is_connection() {
            return None;
        }
        let new = self.insert(i + 1, src.kind.clone());
        if let Some(t) = self.tab_mut_by_id(new) {
            t.theme_override = src.theme_override;
            t.font_size = src.font_size;
            t.title = src.title;
        }
        self.activate(new);
        Some(new)
    }

    /// Opens the most recently closed tab again (without its old connection:
    /// a session tab has to connect anew).
    pub fn reopen_closed(&mut self) -> Option<u64> {
        let c = self.closed.pop_front()?;
        if c.kind.is_singleton() {
            return Some(self.open(c.kind));
        }
        let id = self.insert(c.index, c.kind);
        if let Some(t) = self.tab_mut_by_id(id) {
            t.title = c.title;
            t.theme_override = c.theme_override;
            t.font_size = c.font_size;
        }
        self.activate(id);
        Some(id)
    }

    // ----- focus & navigation ---------------------------------------------------

    /// Focuses a tab (showing it again if it was hidden). In a split, a tab
    /// already shown in the other pane just takes the focus; any other tab
    /// replaces the content of the focused pane.
    pub fn activate(&mut self, id: u64) {
        let Some(idx) = self.index_of(id) else {
            return;
        };
        self.tabs[idx].hidden_at = None;
        let current = self.active_id();
        if let Some(split) = self.split.as_mut() {
            if split.other == id {
                if let Some(cur) = current {
                    split.other = cur;
                    split.focus_second = !split.focus_second;
                }
            }
        }
        self.active = idx;
        self.fix_split();
    }

    /// Moves the focus to the other split pane.
    pub fn focus_other_pane(&mut self) {
        if let Some(other) = self.split.filter(|s| !s.maximized).map(|s| s.other) {
            self.activate(other);
        }
    }

    fn visible_ids(&self) -> Vec<u64> {
        self.visible().map(|(_, t)| t.id).collect()
    }

    fn step(&mut self, forward: bool) {
        let ids = self.visible_ids();
        if ids.is_empty() {
            return;
        }
        let pos = self
            .active_id()
            .and_then(|a| ids.iter().position(|i| *i == a));
        let next = match (pos, forward) {
            (None, _) => 0,
            (Some(p), true) => (p + 1) % ids.len(),
            (Some(p), false) => (p + ids.len() - 1) % ids.len(),
        };
        self.activate(ids[next]);
    }

    pub fn next(&mut self) {
        self.step(true);
    }

    pub fn prev(&mut self) {
        self.step(false);
    }

    /// Focuses the n-th visible tab (0-based); `usize::MAX` = the last one.
    pub fn activate_position(&mut self, n: usize) {
        let ids = self.visible_ids();
        let pick = if n == usize::MAX {
            ids.last()
        } else {
            ids.get(n)
        };
        if let Some(id) = pick.copied() {
            self.activate(id);
        }
    }

    // ----- closing --------------------------------------------------------------

    /// Closes one tab. Returns it; its connection is dropped by the app once
    /// the tab is gone from the workspace.
    pub fn close(&mut self, id: u64) -> Option<Tab> {
        let idx = self.index_of(id)?;
        let was_active = self.active_id() == Some(id);
        if self.split.is_some_and(|s| s.other == id) {
            self.split = None;
        }
        // In a split, closing the focused tab hands the focus to the other
        // pane, which then becomes the single view.
        let successor = if was_active {
            match self.split.take() {
                Some(s) => Some(s.other),
                None => self.neighbour(idx),
            }
        } else {
            None
        };
        let active_id = self.tabs.get(self.active).map(|t| t.id);
        let removed = self.tabs.remove(idx);
        self.remember_closed(&removed, idx);
        let target = successor.or(active_id.filter(|a| *a != id));
        self.active = target.and_then(|t| self.index_of(t)).unwrap_or(0);
        self.fix_split();
        Some(removed)
    }

    /// The visible tab to focus when the tab at `idx` goes away: the next
    /// one to the right, else to the left.
    fn neighbour(&self, idx: usize) -> Option<u64> {
        let right = self.tabs[idx + 1..].iter().find(|t| !t.is_hidden());
        let left = self.tabs[..idx].iter().rev().find(|t| !t.is_hidden());
        right.or(left).map(|t| t.id)
    }

    fn remember_closed(&mut self, tab: &Tab, index: usize) {
        if tab.kind == TabKind::NewTab {
            return;
        }
        self.closed.push_front(ClosedTab {
            kind: tab.kind.clone(),
            title: tab.title.clone(),
            theme_override: tab.theme_override.clone(),
            font_size: tab.font_size,
            index,
        });
        self.closed.truncate(MAX_CLOSED);
    }

    /// Ids "Close other tabs" would close: visible, unpinned, not `id`.
    pub fn others_of(&self, id: u64) -> Vec<u64> {
        self.visible()
            .filter(|(_, t)| t.id != id && !t.pinned)
            .map(|(_, t)| t.id)
            .collect()
    }

    /// Ids "Close tabs to the right" would close.
    pub fn right_of(&self, id: u64) -> Vec<u64> {
        let Some(idx) = self.index_of(id) else {
            return Vec::new();
        };
        self.tabs[idx + 1..]
            .iter()
            .filter(|t| !t.is_hidden() && !t.pinned)
            .map(|t| t.id)
            .collect()
    }

    pub fn close_many(&mut self, ids: &[u64]) {
        for id in ids {
            self.close(*id);
        }
    }

    /// Closes every tab showing the given session (used on delete).
    pub fn close_session_tabs(&mut self, session: Uuid) {
        let ids: Vec<u64> = self
            .tabs
            .iter()
            .filter(|t| t.kind == TabKind::Session(session))
            .map(|t| t.id)
            .collect();
        self.close_many(&ids);
    }

    // ----- hiding -----------------------------------------------------------------

    /// Hides a tab without closing it. Its connection keeps running.
    pub fn hide(&mut self, id: u64) {
        let Some(idx) = self.index_of(id) else {
            return;
        };
        if self.tabs[idx].is_hidden() {
            return;
        }
        let was_active = self.active_id() == Some(id);
        let successor = if was_active {
            match self.split.take() {
                Some(s) => Some(s.other),
                None => self.neighbour(idx),
            }
        } else {
            if self.split.is_some_and(|s| s.other == id) {
                self.split = None;
            }
            None
        };
        self.tabs[idx].hidden_at = Some(SystemTime::now());
        if let Some(next) = successor {
            self.activate(next);
        }
    }

    pub fn unhide(&mut self, id: u64) {
        if let Some(t) = self.tab_mut_by_id(id) {
            t.hidden_at = None;
        }
        if self.active().is_none() {
            self.activate(id);
        }
    }

    pub fn show_all(&mut self) {
        let ids: Vec<u64> = self.hidden().map(|t| t.id).collect();
        for id in ids {
            self.unhide(id);
        }
    }

    // ----- order ----------------------------------------------------------------

    fn pinned_count(&self) -> usize {
        self.tabs.iter().take_while(|t| t.pinned).count()
    }

    /// Moves a tab to position `to` (an index into [`tabs`](Self::tabs) as it
    /// is before the move). Pinned tabs stay before unpinned ones.
    pub fn move_tab(&mut self, id: u64, to: usize) {
        let Some(from) = self.index_of(id) else {
            return;
        };
        let active_id = self.tabs.get(self.active).map(|t| t.id);
        let tab = self.tabs.remove(from);
        let mut to = if to > from { to - 1 } else { to };
        let pinned = self.pinned_count();
        to = if tab.pinned {
            to.min(pinned)
        } else {
            to.clamp(pinned, self.tabs.len())
        };
        self.tabs.insert(to, tab);
        if let Some(a) = active_id.and_then(|a| self.index_of(a)) {
            self.active = a;
        }
    }

    pub fn set_pinned(&mut self, id: u64, pinned: bool) {
        let Some(idx) = self.index_of(id) else {
            return;
        };
        if self.tabs[idx].pinned == pinned {
            return;
        }
        let active_id = self.tabs.get(self.active).map(|t| t.id);
        let mut tab = self.tabs.remove(idx);
        tab.pinned = pinned;
        // End of the pinned block either way.
        let at = self.pinned_count();
        self.tabs.insert(at, tab);
        if let Some(a) = active_id.and_then(|a| self.index_of(a)) {
            self.active = a;
        }
    }

    pub fn rename(&mut self, id: u64, title: Option<String>) {
        if let Some(t) = self.tab_mut_by_id(id) {
            t.title = title
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
        }
    }

    // ----- split ----------------------------------------------------------------

    /// Single view (`None`) or a split. The second pane shows the next
    /// visible tab, or a new landing tab when there is no other one.
    pub fn set_split(&mut self, dir: Option<SplitDir>) {
        let Some(dir) = dir else {
            self.split = None;
            return;
        };
        if self.active().is_none() {
            self.new_tab();
        }
        if let Some(s) = self.split.as_mut() {
            s.dir = dir;
            s.maximized = false;
            return;
        }
        let active = self.active_id().unwrap_or_default();
        let ids = self.visible_ids();
        let pos = ids.iter().position(|i| *i == active).unwrap_or(0);
        let other = ids
            .get(pos + 1)
            .or_else(|| pos.checked_sub(1).and_then(|p| ids.get(p)))
            .copied();
        let other = match other {
            Some(o) => o,
            None => {
                let i = self.index_of(active).unwrap_or(0) + 1;
                self.insert(i, TabKind::NewTab)
            }
        };
        self.split = Some(Split {
            dir,
            other,
            focus_second: false,
            ratio: 0.5,
            maximized: false,
        });
    }

    /// Shows a tab in the pane that does not have focus (splitting first if
    /// needed). The tab is moved, not copied: it keeps its connection.
    pub fn open_in_split(&mut self, id: u64, dir: SplitDir) {
        if self.index_of(id).is_none() || self.active_id() == Some(id) {
            return;
        }
        if let Some(t) = self.tab_mut_by_id(id) {
            t.hidden_at = None;
        }
        match self.split.as_mut() {
            Some(s) => {
                s.other = id;
                s.dir = dir;
                s.maximized = false;
            }
            None => {
                self.split = Some(Split {
                    dir,
                    other: id,
                    focus_second: false,
                    ratio: 0.5,
                    maximized: false,
                })
            }
        }
    }

    /// Closes one pane of the split; its tab stays open in the tab strip and
    /// the other pane becomes the single view.
    pub fn close_pane(&mut self, id: u64) {
        let Some(s) = self.split else {
            return;
        };
        if self.active_id() == Some(id) {
            self.split = None;
            self.activate(s.other);
        } else if s.other == id {
            self.split = None;
        }
    }

    pub fn toggle_maximize(&mut self) {
        if let Some(s) = self.split.as_mut() {
            s.maximized = !s.maximized;
        }
    }

    pub fn set_ratio(&mut self, ratio: f32) {
        if let Some(s) = self.split.as_mut() {
            s.ratio = ratio.clamp(MIN_SPLIT_RATIO, 1.0 - MIN_SPLIT_RATIO);
        }
    }

    /// Ratio back to half, maximize off.
    pub fn reset_layout(&mut self) {
        if let Some(s) = self.split.as_mut() {
            s.ratio = 0.5;
            s.maximized = false;
        }
    }

    fn fix_split(&mut self) {
        if let Some(s) = self.split {
            let active = self.active_id();
            let other_ok = self.get(s.other).is_some_and(|t| !t.is_hidden());
            if active.is_none() || !other_ok || active == Some(s.other) {
                self.split = None;
            }
        }
    }

    // ----- persistence ------------------------------------------------------------

    pub fn snapshot(&self) -> WorkspaceSnapshot {
        let index = |id: u64| self.index_of(id);
        WorkspaceSnapshot {
            tabs: self
                .tabs
                .iter()
                .map(|t| SavedTab {
                    kind: t.kind.clone(),
                    title: t.title.clone(),
                    pinned: t.pinned,
                    hidden_since: t.hidden_at.map(unix_secs),
                    font_size: t.font_size,
                    theme: t.theme_override.clone(),
                })
                .collect(),
            active: self.active,
            split: self.split.and_then(|s| {
                Some(SavedSplit {
                    dir: s.dir,
                    other: index(s.other)?,
                    focus_second: s.focus_second,
                    ratio: s.ratio,
                    maximized: s.maximized,
                })
            }),
        }
    }

    /// Rebuilds the tabs of a snapshot, skipping the ones `keep` rejects
    /// (sessions deleted meanwhile). No connection is started.
    pub fn restore(snap: &WorkspaceSnapshot, keep: impl Fn(&TabKind) -> bool) -> Self {
        let mut w = Workspace::default();
        let mut ids = vec![None; snap.tabs.len()];
        for (i, saved) in snap.tabs.iter().enumerate() {
            if !keep(&saved.kind) {
                continue;
            }
            w.next_id += 1;
            let mut tab = Tab::new(w.next_id, saved.kind.clone());
            tab.title = saved.title.clone();
            // Pinned tabs must form the leading block.
            tab.pinned = saved.pinned && w.tabs.iter().all(|t| t.pinned);
            tab.hidden_at = saved.hidden_since.map(from_unix_secs);
            tab.font_size = saved.font_size.filter(|f| f.is_finite());
            tab.theme_override = saved.theme.clone();
            ids[i] = Some(tab.id);
            w.tabs.push(tab);
        }
        let id_at = |i: usize| ids.get(i).copied().flatten();
        w.active = id_at(snap.active)
            .and_then(|id| w.index_of(id))
            .or_else(|| w.visible().map(|(i, _)| i).next())
            .unwrap_or(0);
        if let Some(s) = &snap.split {
            if let Some(other) = id_at(s.other) {
                w.split = Some(Split {
                    dir: s.dir,
                    other,
                    focus_second: s.focus_second,
                    ratio: s.ratio.clamp(MIN_SPLIT_RATIO, 1.0 - MIN_SPLIT_RATIO),
                    maximized: s.maximized,
                });
                w.fix_split();
            }
        }
        w
    }
}

fn unix_secs(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn from_unix_secs(s: u64) -> SystemTime {
    UNIX_EPOCH + std::time::Duration::from_secs(s)
}

/// The workspace as stored in `state.json` (no connection state).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceSnapshot {
    pub tabs: Vec<SavedTab>,
    pub active: usize,
    pub split: Option<SavedSplit>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedTab {
    pub kind: TabKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// Unix seconds; present = hidden.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden_since: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedSplit {
    pub dir: SplitDir,
    /// Index into `tabs` of the tab in the unfocused pane.
    pub other: usize,
    #[serde(default)]
    pub focus_second: bool,
    #[serde(default = "half")]
    pub ratio: f32,
    #[serde(default)]
    pub maximized: bool,
}

fn half() -> f32 {
    0.5
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sessions(w: &mut Workspace, n: usize) -> Vec<u64> {
        (0..n)
            .map(|_| w.push(TabKind::Session(Uuid::new_v4())))
            .collect()
    }

    #[test]
    fn singleton_tabs_are_reused() {
        let mut w = Workspace::default();
        let welcome = w.open(TabKind::Welcome);
        w.open(TabKind::Settings);
        assert_eq!(w.open(TabKind::Welcome), welcome);
        assert_eq!(w.len(), 2);
        let id = Uuid::new_v4();
        w.open(TabKind::Session(id));
        w.open(TabKind::Session(id));
        assert_eq!(w.len(), 4, "session tabs may be opened more than once");
    }

    #[test]
    fn new_tab_is_an_empty_landing_tab_not_a_copy_of_the_active_session() {
        let mut w = Workspace::default();
        let s = Uuid::new_v4();
        let ssh = w.push(TabKind::Session(s));
        let new = w.new_tab();
        assert_ne!(new, ssh);
        assert_eq!(w.active().unwrap().kind, TabKind::NewTab);
        assert_eq!(w.session_ids(), vec![s], "no second session tab");
        // A second New Tab is another empty tab, still no session.
        w.new_tab();
        assert_eq!(w.session_ids(), vec![s]);
        assert_eq!(w.get(ssh).unwrap().kind, TabKind::Session(s));
    }

    #[test]
    fn landing_tab_becomes_a_session_in_place() {
        let mut w = Workspace::default();
        let t = w.new_tab();
        let s = Uuid::new_v4();
        assert!(w.replace_kind(t, TabKind::Session(s)));
        assert_eq!(w.get(t).unwrap().kind, TabKind::Session(s));
        // A connection tab is never repurposed.
        assert!(!w.replace_kind(t, TabKind::LocalShell));
    }

    #[test]
    fn duplicate_is_explicit_and_gets_a_new_id() {
        let mut w = Workspace::default();
        let s = Uuid::new_v4();
        let a = w.push(TabKind::Session(s));
        w.push(TabKind::LocalShell);
        w.tab_mut_by_id(a).unwrap().font_size = Some(18.0);
        let copy = w.duplicate(a).unwrap();
        assert_ne!(copy, a);
        assert_eq!(w.index_of(copy), Some(w.index_of(a).unwrap() + 1));
        assert_eq!(w.get(copy).unwrap().font_size, Some(18.0));
        assert_eq!(w.active_id(), Some(copy));
        let landing = w.new_tab();
        assert_eq!(w.duplicate(landing), None, "nothing to duplicate");
    }

    #[test]
    fn closing_keeps_focus_on_a_neighbour_and_can_be_reopened() {
        let mut w = Workspace::default();
        let ids = sessions(&mut w, 3);
        w.activate(ids[1]);
        let kind = w.get(ids[1]).unwrap().kind.clone();
        w.close(ids[1]);
        assert_eq!(w.active_id(), Some(ids[2]), "right neighbour");
        w.close(ids[2]);
        assert_eq!(w.active_id(), Some(ids[0]));
        let back = w.reopen_closed().unwrap();
        assert_ne!(back, ids[2], "a reopened tab is a new tab");
        let back2 = w.reopen_closed().unwrap();
        assert_eq!(w.get(back2).unwrap().kind, kind);
        assert_eq!(w.index_of(back2), Some(1), "back at its old position");
        w.close(ids[0]);
        w.close(back);
        w.close(back2);
        assert!(w.is_empty());
        assert!(w.active().is_none());
    }

    #[test]
    fn closing_a_background_tab_keeps_the_active_one() {
        let mut w = Workspace::default();
        let ids = sessions(&mut w, 3);
        w.activate(ids[2]);
        w.close(ids[0]);
        assert_eq!(w.active_id(), Some(ids[2]));
    }

    #[test]
    fn next_prev_wrap_and_skip_hidden_tabs() {
        let mut w = Workspace::default();
        let ids = sessions(&mut w, 4);
        w.hide(ids[1]);
        w.activate(ids[0]);
        w.next();
        assert_eq!(w.active_id(), Some(ids[2]));
        w.prev();
        w.prev();
        assert_eq!(w.active_id(), Some(ids[3]));
        w.activate_position(1);
        assert_eq!(w.active_id(), Some(ids[2]));
        w.activate_position(usize::MAX);
        assert_eq!(w.active_id(), Some(ids[3]));
    }

    #[test]
    fn hidden_tabs_stay_open_and_restore() {
        let mut w = Workspace::default();
        let ids = sessions(&mut w, 3);
        w.activate(ids[1]);
        w.hide(ids[1]);
        assert_eq!(w.len(), 3, "hidden, not closed");
        assert!(w.get(ids[1]).unwrap().is_hidden());
        assert_eq!(
            w.active_id(),
            Some(ids[2]),
            "another visible tab takes over"
        );
        assert_eq!(w.visible_count(), 2);
        assert_eq!(w.hidden().count(), 1);
        w.unhide(ids[1]);
        assert!(!w.get(ids[1]).unwrap().is_hidden());
        assert_eq!(
            w.active_id(),
            Some(ids[2]),
            "restoring does not steal focus"
        );
        // Hiding everything leaves no active tab (the landing page shows).
        for id in &ids {
            w.hide(*id);
        }
        assert!(w.active().is_none());
        assert_eq!(w.len(), 3);
        w.show_all();
        assert_eq!(w.visible_count(), 3);
        assert!(w.active().is_some());
    }

    #[test]
    fn activating_a_hidden_tab_shows_it() {
        let mut w = Workspace::default();
        let ids = sessions(&mut w, 2);
        w.hide(ids[0]);
        w.activate(ids[0]);
        assert!(!w.get(ids[0]).unwrap().is_hidden());
        assert_eq!(w.active_id(), Some(ids[0]));
    }

    #[test]
    fn moving_tabs_keeps_ids_and_focus() {
        let mut w = Workspace::default();
        let ids = sessions(&mut w, 4);
        w.activate(ids[1]);
        w.move_tab(ids[3], 0);
        let order: Vec<u64> = w.tabs().iter().map(|t| t.id).collect();
        assert_eq!(order, vec![ids[3], ids[0], ids[1], ids[2]]);
        assert_eq!(w.active_id(), Some(ids[1]));
        // Moving right: `to` is the gap before which the tab lands.
        w.move_tab(ids[3], 4);
        let order: Vec<u64> = w.tabs().iter().map(|t| t.id).collect();
        assert_eq!(order, ids);
    }

    #[test]
    fn pinned_tabs_lead_and_survive_close_others() {
        let mut w = Workspace::default();
        let ids = sessions(&mut w, 4);
        w.set_pinned(ids[2], true);
        assert_eq!(w.tabs()[0].id, ids[2]);
        // An unpinned tab cannot be dropped before a pinned one.
        w.move_tab(ids[3], 0);
        assert_eq!(w.tabs()[0].id, ids[2]);
        assert_eq!(w.tabs()[1].id, ids[3]);
        w.hide(ids[0]);
        let others = w.others_of(ids[1]);
        assert_eq!(others, vec![ids[3]], "pinned and hidden tabs are kept");
        w.close_many(&others);
        assert_eq!(w.len(), 3);
        assert_eq!(w.right_of(ids[2]), vec![ids[1]]);
    }

    #[test]
    fn rename_trims_and_clears() {
        let mut w = Workspace::default();
        let id = w.push(TabKind::LocalShell);
        w.rename(id, Some("  build box ".into()));
        assert_eq!(w.get(id).unwrap().title.as_deref(), Some("build box"));
        w.rename(id, Some("   ".into()));
        assert_eq!(w.get(id).unwrap().title, None);
    }

    #[test]
    fn split_panes_focus_and_close() {
        let mut w = Workspace::default();
        let ids = sessions(&mut w, 2);
        w.activate(ids[0]);
        w.set_split(Some(SplitDir::Vertical));
        assert_eq!(w.panes(), Some((ids[0], ids[1])));
        // Focusing the other pane keeps both panes where they are.
        w.focus_other_pane();
        assert_eq!(w.active_id(), Some(ids[1]));
        assert_eq!(w.panes(), Some((ids[0], ids[1])));
        w.set_ratio(0.95);
        assert_eq!(w.split().unwrap().ratio, 1.0 - MIN_SPLIT_RATIO);
        w.toggle_maximize();
        assert_eq!(w.panes(), None, "maximized: one pane");
        w.toggle_maximize();
        // Closing a pane keeps its tab open; the other pane remains.
        w.close_pane(ids[1]);
        assert!(w.split().is_none());
        assert_eq!(w.len(), 2);
        assert_eq!(w.active_id(), Some(ids[0]));
    }

    #[test]
    fn split_with_a_single_tab_adds_a_landing_tab() {
        let mut w = Workspace::default();
        let a = w.push(TabKind::LocalShell);
        w.set_split(Some(SplitDir::Horizontal));
        let (first, second) = w.panes().unwrap();
        assert_eq!(first, a);
        assert_eq!(w.get(second).unwrap().kind, TabKind::NewTab);
    }

    #[test]
    fn open_in_split_moves_the_tab_and_closing_it_ends_the_split() {
        let mut w = Workspace::default();
        let ids = sessions(&mut w, 3);
        w.activate(ids[0]);
        w.open_in_split(ids[2], SplitDir::Horizontal);
        assert_eq!(w.panes(), Some((ids[0], ids[2])));
        assert_eq!(w.len(), 3, "moved, not copied");
        // Replacing the focused pane's tab keeps the split.
        w.activate(ids[1]);
        assert_eq!(w.panes(), Some((ids[1], ids[2])));
        w.close(ids[2]);
        assert!(w.split().is_none());
        // Closing the focused tab of a split gives focus to the other pane.
        w.open_in_split(ids[0], SplitDir::Vertical);
        w.close(ids[1]);
        assert_eq!(w.active_id(), Some(ids[0]));
        assert!(w.split().is_none());
    }

    #[test]
    fn hiding_a_split_tab_ends_the_split() {
        let mut w = Workspace::default();
        let ids = sessions(&mut w, 3);
        w.activate(ids[0]);
        w.open_in_split(ids[1], SplitDir::Vertical);
        w.hide(ids[1]);
        assert!(w.split().is_none());
        assert_eq!(w.active_id(), Some(ids[0]));
        w.open_in_split(ids[2], SplitDir::Vertical);
        w.hide(ids[0]);
        assert_eq!(w.active_id(), Some(ids[2]), "the other pane takes over");
    }

    #[test]
    fn close_session_tabs_removes_all() {
        let mut w = Workspace::default();
        let id = Uuid::new_v4();
        w.push(TabKind::Session(id));
        w.push(TabKind::Welcome);
        w.push(TabKind::Session(id));
        w.close_session_tabs(id);
        assert_eq!(w.len(), 1);
        assert_eq!(w.tabs()[0].kind, TabKind::Welcome);
    }

    #[test]
    fn snapshot_round_trip_keeps_order_pins_hidden_zoom_and_split() {
        let mut w = Workspace::default();
        let ids = sessions(&mut w, 3);
        let shell = w.push(TabKind::LocalShell);
        w.set_pinned(ids[2], true);
        w.rename(ids[0], Some("prod".into()));
        w.tab_mut_by_id(shell).unwrap().font_size = Some(20.0);
        w.hide(ids[1]);
        w.activate(ids[0]);
        w.open_in_split(shell, SplitDir::Horizontal);
        w.set_ratio(0.3);

        let snap = w.snapshot();
        let json = serde_json::to_string(&snap).unwrap();
        let back: WorkspaceSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(back, snap);
        let r = Workspace::restore(&back, |_| true);
        let kinds = |w: &Workspace| w.tabs().iter().map(|t| t.kind.clone()).collect::<Vec<_>>();
        assert_eq!(kinds(&r), kinds(&w));
        assert!(r.tabs()[0].pinned);
        assert!(r.tabs()[2].is_hidden());
        assert_eq!(r.tabs()[1].title.as_deref(), Some("prod"));
        assert_eq!(r.tabs()[3].font_size, Some(20.0));
        assert_eq!(r.active().unwrap().kind, w.active().unwrap().kind);
        let s = r.split().unwrap();
        assert_eq!(s.dir, SplitDir::Horizontal);
        assert!((s.ratio - 0.3).abs() < 1e-6);
        assert_eq!(r.get(s.other).unwrap().kind, TabKind::LocalShell);
    }

    #[test]
    fn restore_skips_rejected_tabs_and_keeps_a_valid_focus() {
        let mut w = Workspace::default();
        let gone = Uuid::new_v4();
        w.push(TabKind::LocalShell);
        w.push(TabKind::Session(gone));
        let snap = w.snapshot();
        let r = Workspace::restore(&snap, |k| *k != TabKind::Session(gone));
        assert_eq!(r.len(), 1);
        assert_eq!(r.active().unwrap().kind, TabKind::LocalShell);
    }
}
