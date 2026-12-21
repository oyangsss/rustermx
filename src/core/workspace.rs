//! Tab and split-view model of the main work area.
//!
//! Pure data: the UI renders it, the app mutates it through actions. Live
//! terminals are kept by the app keyed by `Tab::id`, which is stable for the
//! lifetime of the tab.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabKind {
    Welcome,
    Session(Uuid),
    /// A local shell, not tied to a saved session.
    LocalShell,
    Settings,
    Themes,
}

impl TabKind {
    /// Singleton tabs are focused instead of opened twice.
    fn is_singleton(&self) -> bool {
        !matches!(self, TabKind::Session(_) | TabKind::LocalShell)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SplitDir {
    /// Panes side by side.
    Vertical,
    /// Panes stacked.
    Horizontal,
}

#[derive(Debug, Clone)]
pub struct Tab {
    pub id: u64,
    pub kind: TabKind,
    /// Per-tab terminal theme override (highest precedence).
    pub theme_override: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Split {
    pub dir: SplitDir,
    /// Tab id shown in the secondary pane.
    pub secondary: u64,
}

#[derive(Debug, Default)]
pub struct Workspace {
    tabs: Vec<Tab>,
    active: usize,
    next_id: u64,
    split: Option<Split>,
}

impl Workspace {
    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn active_index(&self) -> usize {
        self.active
    }

    pub fn active(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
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

    /// Opens a tab, focusing an existing one for singleton kinds.
    pub fn open(&mut self, kind: TabKind) -> usize {
        if kind.is_singleton() {
            if let Some(i) = self.tabs.iter().position(|t| t.kind == kind) {
                self.activate(i);
                return i;
            }
        }
        self.push(kind)
    }

    /// Always appends a new tab and focuses it.
    pub fn push(&mut self, kind: TabKind) -> usize {
        let idx = self.append(kind);
        self.activate(idx);
        idx
    }

    fn append(&mut self, kind: TabKind) -> usize {
        self.next_id += 1;
        self.tabs.push(Tab {
            id: self.next_id,
            kind,
            theme_override: None,
        });
        self.tabs.len() - 1
    }

    pub fn activate(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        if let (Some(split), Some(current)) = (self.split.as_mut(), self.tabs.get(self.active)) {
            if self.tabs[idx].id == split.secondary {
                // Clicking the secondary pane's tab swaps the panes.
                split.secondary = current.id;
            }
        }
        self.active = idx;
        self.fix_split();
    }

    pub fn close(&mut self, idx: usize) -> Option<Tab> {
        if idx >= self.tabs.len() {
            return None;
        }
        let removed = self.tabs.remove(idx);
        if idx < self.active || (idx == self.active && self.active >= self.tabs.len()) {
            self.active = self.active.saturating_sub(1);
        }
        self.fix_split();
        Some(removed)
    }

    pub fn close_others(&mut self, idx: usize) {
        if let Some(keep) = self.tabs.get(idx).cloned() {
            self.tabs = vec![keep];
            self.active = 0;
            self.split = None;
        }
    }

    /// Closes every tab showing the given session (used on delete).
    pub fn close_session_tabs(&mut self, session: Uuid) {
        while let Some(i) = self
            .tabs
            .iter()
            .position(|t| t.kind == TabKind::Session(session))
        {
            self.close(i);
        }
    }

    pub fn next(&mut self) {
        if !self.tabs.is_empty() {
            self.activate((self.active + 1) % self.tabs.len());
        }
    }

    pub fn prev(&mut self) {
        if !self.tabs.is_empty() {
            self.activate((self.active + self.tabs.len() - 1) % self.tabs.len());
        }
    }

    /// Enables or disables the split view. When enabling and there is no
    /// other tab, a Welcome tab is created for the secondary pane.
    pub fn set_split(&mut self, dir: Option<SplitDir>) {
        let Some(dir) = dir else {
            self.split = None;
            return;
        };
        if self.tabs.is_empty() {
            self.push(TabKind::Welcome);
        }
        let secondary = match self.split {
            Some(s) if self.index_of(s.secondary).is_some() => s.secondary,
            _ => {
                let other = if self.active + 1 < self.tabs.len() {
                    Some(self.active + 1)
                } else if self.active > 0 {
                    Some(self.active - 1)
                } else {
                    None
                };
                match other {
                    Some(i) => self.tabs[i].id,
                    None => {
                        let i = self.append(TabKind::Welcome);
                        self.tabs[i].id
                    }
                }
            }
        };
        self.split = Some(Split { dir, secondary });
    }

    /// Shows the given tab in the secondary pane.
    pub fn open_in_split(&mut self, idx: usize, dir: SplitDir) {
        let Some(tab) = self.tabs.get(idx) else {
            return;
        };
        let id = tab.id;
        if idx == self.active {
            return;
        }
        self.split = Some(Split { dir, secondary: id });
    }

    fn fix_split(&mut self) {
        if let Some(s) = self.split {
            let active_id = self.tabs.get(self.active).map(|t| t.id);
            if self.tabs.len() < 2
                || self.index_of(s.secondary).is_none()
                || active_id == Some(s.secondary)
            {
                self.split = None;
            }
        }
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn singleton_tabs_are_reused() {
        let mut w = Workspace::default();
        w.open(TabKind::Welcome);
        w.open(TabKind::Settings);
        assert_eq!(w.open(TabKind::Welcome), 0);
        assert_eq!(w.len(), 2);
        let id = Uuid::new_v4();
        w.open(TabKind::Session(id));
        w.open(TabKind::Session(id));
        assert_eq!(w.len(), 4, "session tabs may be opened more than once");
    }

    #[test]
    fn closing_keeps_active_index_valid() {
        let mut w = Workspace::default();
        for _ in 0..3 {
            w.push(TabKind::Session(Uuid::new_v4()));
        }
        assert_eq!(w.active_index(), 2);
        w.close(2);
        assert_eq!(w.active_index(), 1);
        w.close(0);
        assert_eq!(w.active_index(), 0);
        w.close(0);
        assert!(w.is_empty());
        assert!(w.active().is_none());
    }

    #[test]
    fn next_prev_wrap() {
        let mut w = Workspace::default();
        for _ in 0..3 {
            w.push(TabKind::Session(Uuid::new_v4()));
        }
        w.next();
        assert_eq!(w.active_index(), 0);
        w.prev();
        assert_eq!(w.active_index(), 2);
    }

    #[test]
    fn split_lifecycle() {
        let mut w = Workspace::default();
        w.push(TabKind::Session(Uuid::new_v4()));
        w.set_split(Some(SplitDir::Vertical));
        assert_eq!(w.len(), 2, "a welcome tab fills the empty pane");
        let s = w.split().unwrap();
        assert_ne!(Some(s.secondary), w.active().map(|t| t.id));

        // Activating the secondary tab swaps panes rather than collapsing.
        let sec_idx = w.index_of(s.secondary).unwrap();
        let prev_active = w.active().unwrap().id;
        w.activate(sec_idx);
        assert_eq!(w.split().unwrap().secondary, prev_active);

        // Closing the secondary tab removes the split.
        let sec = w.index_of(w.split().unwrap().secondary).unwrap();
        w.close(sec);
        assert!(w.split().is_none());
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
}
