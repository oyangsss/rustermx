//! Tab, split, panel and zoom actions of [`RustermXApp`].
//!
//! Every action here works on tab ids. A tab's terminal, connection and file
//! manager are keyed by that id in the app, so moving, pinning, hiding,
//! renaming or showing a tab in a split pane never touches its connection;
//! only closing it (the tab leaving the workspace) does, through
//! `prune_terminals`.

use crate::app::RustermXApp;
use crate::core::event::Level;
use crate::core::session::{Protocol, SessionConfig};
use crate::core::settings::{LayoutPreset, NewTabBehavior, ZoomScope, DEFAULT_FONT_SIZE};
use crate::core::workspace::{SplitDir, Tab, TabKind, Workspace};
use crate::ui::actions::{Action, Panel};
use crate::ui::dialogs::Dialog;
use std::time::Instant;
use uuid::Uuid;

/// Group that Quick connect puts its sessions in.
pub const QUICK_CONNECT_GROUP: &str = "Quick connect";

impl RustermXApp {
    /// Handles the tab / workspace / view actions (see `ui::actions`).
    pub(crate) fn apply_workspace(&mut self, action: Action) {
        match action {
            Action::NewTab => match self.settings.general.new_tab {
                NewTabBehavior::Landing => {
                    self.workspace.new_tab();
                }
                NewTabBehavior::LocalShell => self.open_local_shell_in(None),
            },
            Action::OpenSessionIn { session, tab } => self.open_session_in(session, tab),
            Action::OpenLocalShellIn(tab) => self.open_local_shell_in(tab),
            Action::QuickConnect { target, tab } => self.quick_connect(&target, tab),
            Action::DuplicateTab(id) => {
                if let Some(new) = self.workspace.duplicate(id) {
                    self.connect_tab(new);
                }
            }
            Action::ReopenClosedTab => {
                if let Some(id) = self.workspace.reopen_closed() {
                    // The old connection is gone: connect anew, as when
                    // opening the session from the sidebar.
                    if self.workspace.get(id).is_some_and(|t| self.can_start(t)) {
                        self.connect_tab(id);
                    }
                } else {
                    self.notify(Level::Info, "No recently closed tab");
                }
            }
            Action::ActivateTab(id) => self.workspace.activate(id),
            Action::ActivatePosition(n) => self.workspace.activate_position(n),
            Action::CloseTab(id) => {
                self.workspace.close(id);
            }
            Action::CloseActiveTab => {
                if let Some(id) = self.workspace.active_id() {
                    self.workspace.close(id);
                }
            }
            Action::RequestCloseTabs(ids) => {
                let live = ids.iter().filter(|id| self.tab_is_live(**id)).count();
                if live > 0 {
                    self.view.dialog = Some(Dialog::ConfirmCloseTabs { ids, live });
                } else {
                    self.workspace.close_many(&ids);
                }
            }
            Action::RequestCloseOthers(id) => {
                let ids = self.workspace.others_of(id);
                self.apply_workspace(Action::RequestCloseTabs(ids));
            }
            Action::RequestCloseRight(id) => {
                let ids = self.workspace.right_of(id);
                self.apply_workspace(Action::RequestCloseTabs(ids));
            }
            Action::RequestReconnect(id) => {
                if self.tab_is_live(id) {
                    self.view.dialog = Some(Dialog::ConfirmReconnect { id });
                } else {
                    self.connect_tab(id);
                }
            }
            Action::CloseTabs(ids) => self.workspace.close_many(&ids),
            Action::HideTab(id) => self.workspace.hide(id),
            Action::ShowTabs(ids) => {
                for id in ids {
                    self.workspace.unhide(id);
                }
            }
            Action::ShowAllTabs => self.workspace.show_all(),
            Action::ManageHiddenTabs => self.view.hidden_tabs = Some(Default::default()),
            Action::OpenTabSwitcher => self.view.tab_switcher = Some(Default::default()),
            Action::MoveTab { id, to } => self.workspace.move_tab(id, to),
            Action::SetPinned(id, pinned) => self.workspace.set_pinned(id, pinned),
            Action::RequestRenameTab(id) => {
                if let Some(tab) = self.workspace.get(id) {
                    let name = self.tab_label(tab);
                    self.view.dialog = Some(Dialog::RenameTab { id, name });
                }
            }
            Action::RenameTab(id, name) => {
                // Typing the session's own name back clears the override.
                let default = self.workspace.get(id).map(|t| self.default_label(t));
                let name = name.filter(|n| Some(n.trim()) != default.as_deref());
                self.workspace.rename(id, name);
            }
            Action::CopyConnectionDetails(id) => {
                if let Some(text) = self.connection_details(id) {
                    self.clipboard.write(text);
                    self.notify(Level::Info, "Connection details copied");
                }
            }
            Action::NextTab => self.workspace.next(),
            Action::PrevTab => self.workspace.prev(),
            Action::SetSplit(dir) => {
                if dir.is_none() || self.settings.appearance.split_terminals {
                    self.workspace.set_split(dir);
                }
            }
            Action::OpenInSplit(id, dir) => {
                if self.settings.appearance.split_terminals {
                    self.workspace.open_in_split(id, dir);
                }
            }
            Action::FocusOtherPane => self.workspace.focus_other_pane(),
            Action::ClosePane(id) => self.workspace.close_pane(id),
            Action::ToggleMaximizePane => self.workspace.toggle_maximize(),
            Action::ResetLayout => self.workspace.reset_layout(),
            Action::RestoreDefaultLayout => self.restore_default_layout(),
            Action::TogglePanel(panel) => self.toggle_panel(panel),
            Action::ToggleFullscreen => {
                self.view.fullscreen = !self.view.fullscreen;
                self.egui_ctx
                    .send_viewport_cmd(eframe::egui::ViewportCommand::Fullscreen(
                        self.view.fullscreen,
                    ));
            }
            Action::Zoom { tab, steps } => self.zoom(tab, steps),
            Action::ResetZoom(tab) => self.reset_zoom(tab),
            _ => debug_assert!(false, "not a workspace action"),
        }
    }

    // ----- queries used by the views ------------------------------------------

    /// Does the tab have an open (or opening) connection?
    pub fn tab_is_live(&self, id: u64) -> bool {
        self.terminals.get(&id).is_some_and(|t| t.state.is_open())
    }

    /// The name a tab shows when the user has not renamed it.
    pub fn default_label(&self, tab: &Tab) -> String {
        match &tab.kind {
            TabKind::Welcome => "Welcome".into(),
            TabKind::NewTab => "New tab".into(),
            TabKind::Settings => "Settings".into(),
            TabKind::Themes => "Themes".into(),
            TabKind::LocalShell => "Local shell".into(),
            TabKind::Session(id) => self
                .sessions
                .get(*id)
                .map(|s| s.name.clone())
                .unwrap_or_else(|| "(deleted session)".into()),
        }
    }

    pub fn tab_label(&self, tab: &Tab) -> String {
        tab.title.clone().unwrap_or_else(|| self.default_label(tab))
    }

    /// Terminal font size of a tab (its zoom, else the default size).
    pub fn font_size_for(&self, tab: &Tab) -> f32 {
        let t = &self.settings.terminal;
        // This tab's zoom, else its session's size, else the default.
        let base = self
            .session_of(tab)
            .and_then(|s| s.font_size)
            .unwrap_or(t.font_size);
        let size = match t.zoom.scope {
            ZoomScope::PerTab => tab.font_size.unwrap_or(base),
            ZoomScope::Global => base,
        };
        t.zoom.clamp(size)
    }

    /// "name — user@host:port (SSH)" for the clipboard.
    pub fn connection_details(&self, id: u64) -> Option<String> {
        let tab = self.workspace.get(id)?;
        Some(match &tab.kind {
            TabKind::Session(sid) => {
                let s = self.sessions.get(*sid)?;
                format!("{} — {} ({})", s.name, s.endpoint(), s.protocol.label())
            }
            TabKind::LocalShell => "Local shell".into(),
            _ => return None,
        })
    }

    fn can_start(&self, tab: &Tab) -> bool {
        match tab.kind {
            TabKind::LocalShell => true,
            TabKind::Session(id) => self
                .sessions
                .get(id)
                .is_some_and(|s| crate::connections::can_connect(s.protocol)),
            _ => false,
        }
    }

    // ----- opening --------------------------------------------------------------

    /// Shows a saved session in the landing tab `tab`, or in a new tab, and
    /// connects it. Every call makes a new, independent connection.
    pub(crate) fn open_session_in(&mut self, session: Uuid, tab: Option<u64>) {
        let Some(protocol) = self.sessions.get(session).map(|s| s.protocol) else {
            return;
        };
        let kind = TabKind::Session(session);
        let id = match tab {
            Some(t) if self.workspace.replace_kind(t, kind.clone()) => {
                self.workspace.activate(t);
                t
            }
            _ => self.workspace.push(kind),
        };
        self.state.push_recent(session);
        self.view.selected_session = Some(session);
        self.mark_state_dirty();
        if crate::connections::can_connect(protocol) {
            self.connect_tab(id);
        }
    }

    pub(crate) fn open_local_shell_in(&mut self, tab: Option<u64>) {
        let id = match tab {
            Some(t) if self.workspace.replace_kind(t, TabKind::LocalShell) => {
                self.workspace.activate(t);
                t
            }
            _ => self.workspace.push(TabKind::LocalShell),
        };
        self.connect_tab(id);
    }

    /// `[ssh://][user@]host[:port]`: reuses a matching session of the Quick
    /// connect group or creates one there (visible in the sidebar, where it
    /// can be renamed, edited or deleted). No password is stored.
    fn quick_connect(&mut self, target: &str, tab: Option<u64>) {
        let Some((user, host, port)) = parse_target(target) else {
            self.notify(
                Level::Warning,
                "Quick connect: enter user@host or user@host:port",
            );
            return;
        };
        let port = port.unwrap_or(self.settings.ssh.default_port);
        let user = user.unwrap_or_else(|| self.settings.ssh.default_username.clone());
        let existing = self
            .sessions
            .all()
            .iter()
            .find(|s| {
                s.protocol == Protocol::Ssh
                    && s.group == QUICK_CONNECT_GROUP
                    && s.host.eq_ignore_ascii_case(&host)
                    && s.port == port
                    && s.username == user
            })
            .map(|s| s.id);
        let id = match existing {
            Some(id) => id,
            None => {
                let mut s: SessionConfig =
                    self.new_session_template(Protocol::Ssh, QUICK_CONNECT_GROUP.into());
                s.name = if user.is_empty() {
                    host.clone()
                } else {
                    format!("{user}@{host}")
                };
                s.host = host;
                s.port = port;
                s.username = user;
                self.sessions.add(s)
            }
        };
        self.open_session_in(id, tab);
    }

    // ----- zoom -------------------------------------------------------------------

    /// The terminal tab a zoom command applies to.
    fn zoom_target(&self, tab: Option<u64>) -> Option<u64> {
        tab.or_else(|| self.workspace.active_id()).filter(|id| {
            self.workspace
                .get(*id)
                .is_some_and(|t| t.kind.is_connection())
        })
    }

    pub(crate) fn zoom(&mut self, tab: Option<u64>, steps: f32) {
        let target = self.zoom_target(tab);
        let z = self.settings.terminal.zoom.clone();
        match (
            z.scope,
            target.and_then(|id| self.workspace.get(id).cloned()),
        ) {
            (ZoomScope::PerTab, Some(t)) => {
                let size = z.zoomed(self.font_size_for(&t), steps);
                if let Some(t) = self.workspace.tab_mut_by_id(t.id) {
                    t.font_size = Some(size);
                }
                self.flash_zoom(t.id, size);
            }
            _ => {
                let size = z.zoomed(self.settings.terminal.font_size, steps);
                self.set_default_font_size(size);
                if let Some(id) = target {
                    self.flash_zoom(id, size);
                }
            }
        }
    }

    pub(crate) fn reset_zoom(&mut self, tab: Option<u64>) {
        let target = self.zoom_target(tab);
        match (self.settings.terminal.zoom.scope, target) {
            (ZoomScope::PerTab, Some(id)) => {
                if let Some(t) = self.workspace.tab_mut_by_id(id) {
                    t.font_size = None;
                }
                let size = self.settings.terminal.font_size;
                self.flash_zoom(id, self.settings.terminal.zoom.clamp(size));
            }
            _ => {
                let size = self.settings.terminal.zoom.clamp(DEFAULT_FONT_SIZE);
                self.set_default_font_size(size);
                if let Some(id) = target {
                    self.flash_zoom(id, size);
                }
            }
        }
    }

    /// Changes the default terminal size and drops every per-tab zoom, so
    /// all terminals show the new size.
    pub fn set_default_font_size(&mut self, size: f32) {
        self.settings.terminal.font_size = size;
        let ids: Vec<u64> = self.workspace.tabs().iter().map(|t| t.id).collect();
        for id in ids {
            if let Some(t) = self.workspace.tab_mut_by_id(id) {
                t.font_size = None;
            }
        }
        self.mark_settings_dirty();
    }

    fn flash_zoom(&mut self, tab: u64, size: f32) {
        self.view.zoom_flash = Some((tab, size, Instant::now()));
    }

    // ----- panels & layout ------------------------------------------------------------

    fn toggle_panel(&mut self, panel: Panel) {
        let a = &mut self.settings.appearance;
        match panel {
            Panel::Sidebar => a.show_sidebar = !a.show_sidebar,
            Panel::Toolbar => a.show_toolbar = !a.show_toolbar,
            Panel::TabBar => a.show_tab_bar = !a.show_tab_bar,
            Panel::StatusBar => a.show_status_bar = !a.show_status_bar,
            Panel::TransferQueue => a.show_transfer_queue = !a.show_transfer_queue,
            Panel::TimestampGutter => {
                let t = &mut self.settings.terminal;
                t.gutter_timestamps = !t.gutter_timestamps;
            }
            Panel::LineNumberGutter => {
                let t = &mut self.settings.terminal;
                t.gutter_line_numbers = !t.gutter_line_numbers;
            }
            Panel::FileManager => {
                if let Some(id) = self.workspace.active_id() {
                    self.toggle_file_manager(id);
                }
                return;
            }
        }
        self.mark_settings_dirty();
    }

    fn restore_default_layout(&mut self) {
        let a = &mut self.settings.appearance;
        a.show_sidebar = true;
        a.show_toolbar = true;
        a.show_tab_bar = true;
        a.show_status_bar = true;
        a.show_transfer_queue = true;
        let preset = a.default_layout;
        self.mark_settings_dirty();
        match preset {
            LayoutPreset::Single => self.workspace.set_split(None),
            LayoutPreset::Vertical => self.workspace.set_split(Some(SplitDir::Vertical)),
            LayoutPreset::Horizontal => self.workspace.set_split(Some(SplitDir::Horizontal)),
        }
        self.workspace.reset_layout();
        if self.view.fullscreen {
            self.apply_workspace(Action::ToggleFullscreen);
        }
    }

    // ----- persistence --------------------------------------------------------------

    /// Builds the tabs at start-up according to the start-up setting. Saved
    /// tabs come back unconnected; nothing is reconnected automatically.
    pub(crate) fn restore_workspace(&mut self) {
        use crate::core::settings::StartupBehavior;
        match self.settings.general.startup {
            StartupBehavior::Welcome => {
                self.workspace.open(TabKind::Welcome);
            }
            StartupBehavior::RestoreTabs => {
                let sessions = &self.sessions;
                let keep = |k: &TabKind| match k {
                    TabKind::Session(id) => sessions.contains(*id),
                    _ => true,
                };
                match &self.state.workspace {
                    Some(snap) => self.workspace = Workspace::restore(snap, keep),
                    None => {
                        // State written before version 2: session tabs only.
                        for id in self.state.open_sessions.clone() {
                            if self.sessions.contains(id) {
                                self.workspace.push(TabKind::Session(id));
                            }
                        }
                    }
                }
                if self.workspace.is_empty() {
                    self.workspace.open(TabKind::Welcome);
                }
            }
            StartupBehavior::Blank => {}
        }
        // A fresh workspace (nothing saved) starts in the default layout.
        let fresh = self.workspace.split().is_none()
            && (self.settings.general.startup != StartupBehavior::RestoreTabs
                || self.state.workspace.is_none());
        if fresh && self.settings.appearance.split_terminals && !self.workspace.is_empty() {
            match self.settings.appearance.default_layout {
                LayoutPreset::Single => {}
                LayoutPreset::Vertical => self.workspace.set_split(Some(SplitDir::Vertical)),
                LayoutPreset::Horizontal => self.workspace.set_split(Some(SplitDir::Horizontal)),
            }
        }
        self.workspace_fingerprint = self.workspace.fingerprint();
    }

    /// Records the workspace in `state.json` when it changed (cheap check
    /// every frame; the snapshot is only built on a change).
    pub(crate) fn sync_workspace_state(&mut self) {
        let fp = self.workspace.fingerprint();
        if fp == self.workspace_fingerprint {
            return;
        }
        self.workspace_fingerprint = fp;
        self.state.open_sessions = self.workspace.session_ids();
        self.state.workspace = Some(self.workspace.snapshot());
        self.mark_state_dirty();
    }
}

/// Parses `[ssh://][user@]host[:port]`, `[user@][v6addr]:port` included.
pub fn parse_target(input: &str) -> Option<(Option<String>, String, Option<u16>)> {
    let s = input.trim();
    let s = s.strip_prefix("ssh://").unwrap_or(s).trim_end_matches('/');
    let (user, rest) = match s.rsplit_once('@') {
        Some((u, r)) => (Some(u.to_string()).filter(|u| !u.is_empty()), r),
        None => (None, s),
    };
    let (host, port) = if let Some(v6) = rest.strip_prefix('[') {
        let (h, after) = v6.split_once(']')?;
        let port = match after.strip_prefix(':') {
            Some(p) => Some(p.parse().ok()?),
            None if after.is_empty() => None,
            None => return None,
        };
        (h.to_string(), port)
    } else {
        match rest.split_once(':') {
            Some((h, p)) => (h.to_string(), Some(p.parse().ok()?)),
            None => (rest.to_string(), None),
        }
    };
    let valid = !host.is_empty()
        && !host.contains(char::is_whitespace)
        && port != Some(0)
        && user
            .as_deref()
            .is_none_or(|u| !u.contains(char::is_whitespace));
    valid.then_some((user, host, port))
}

impl RustermXApp {
    /// The saved session a tab shows, if any.
    pub fn session_of(&self, tab: &Tab) -> Option<&crate::core::session::SessionConfig> {
        match tab.kind {
            TabKind::Session(id) => self.sessions.get(id),
            _ => None,
        }
    }

    /// Terminal font of a tab: the font hovered in a font picker (preview),
    /// else its session's font, else the default.
    pub fn font_family_for(&self, tab: &Tab) -> String {
        if let Some(f) = &self.view.hover_font {
            return f.clone();
        }
        self.session_of(tab)
            .and_then(|s| s.font_family.clone())
            .unwrap_or_else(|| self.settings.terminal.font_family.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::parse_target;

    #[test]
    fn quick_connect_targets() {
        let p = |s: &str| parse_target(s);
        assert_eq!(
            p("root@prod.example.com:2222"),
            Some((Some("root".into()), "prod.example.com".into(), Some(2222)))
        );
        assert_eq!(p("10.0.0.5"), Some((None, "10.0.0.5".into(), None)));
        assert_eq!(
            p("ssh://deploy@host/"),
            Some((Some("deploy".into()), "host".into(), None))
        );
        assert_eq!(
            p("me@[::1]:22"),
            Some((Some("me".into()), "::1".into(), Some(22)))
        );
        assert_eq!(p(""), None);
        assert_eq!(p("host:notaport"), None);
        assert_eq!(p("host:0"), None);
        assert_eq!(p("bad host"), None);
        assert_eq!(p("[::1]x"), None);
    }
}
