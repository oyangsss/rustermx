//! The `eframe::App`: owns all state, lays out the panels each frame, and
//! applies the actions views produce.

use crate::core::event::{AppEvent, EventBus, Level};
use crate::core::session::{Protocol, SessionConfig};
use crate::core::settings::AppSettings;
use crate::core::snippets::{self, SnippetStore};
use crate::core::state::PersistedState;
use crate::core::workspace::{Tab, TabKind, Workspace};
use crate::session::exporter::{self, ExportSelection};
use crate::session::manager::SessionStore;
use crate::ssh::known_hosts::KnownHosts;
use crate::terminal::session::TerminalSession;
use crate::themes::manager::{ThemeManager, DEFAULT_THEME_ID};
use crate::themes::palette::TerminalTheme;
use crate::ui::actions::{Action, Panel};
use crate::ui::dialogs::{self, Dialog};
use crate::ui::session_editor::SessionEditor;
use crate::ui::style::{self, StyleKey};
use crate::ui::toasts::Toasts;
use crate::ui::tokens::Tokens;
use crate::ui::{conn_prompt, diagnostics, sidebar, statusbar, tabs, toolbar, ViewState};
use crate::utils::clipboard::{Clipboard, Display};
use crate::utils::paths::AppPaths;
use crate::utils::perf;
use crate::utils::process_stats::ProcessStats;
use eframe::egui::{self, Key, KeyboardShortcut, Modifiers};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Settings and state are written at most this often while being edited.
const SAVE_DEBOUNCE: Duration = Duration::from_millis(600);

/// Everything loaded from disk before the window opens.
pub struct Bootstrap {
    pub paths: AppPaths,
    pub settings: AppSettings,
    pub sessions: SessionStore,
    pub snippets: SnippetStore,
    pub themes: ThemeManager,
    pub state: PersistedState,
    pub warnings: Vec<String>,
}

impl Bootstrap {
    pub fn load(paths: AppPaths) -> Self {
        let mut warnings = Vec::new();
        let (settings, w) = AppSettings::load(&paths.settings_file());
        warnings.extend(w);
        let (sessions, w) = SessionStore::load(&paths.sessions_file());
        warnings.extend(w);
        let (snippets, w) = SnippetStore::load(&snippets::file_in(&paths.config_dir));
        warnings.extend(w);
        let (themes, w) = ThemeManager::new(Some(paths.themes_dir()));
        warnings.extend(w);
        let state = PersistedState::load(&paths.state_file());
        Self {
            paths,
            settings,
            sessions,
            snippets,
            themes,
            state,
            warnings,
        }
    }
}

pub struct RustermXApp {
    pub paths: AppPaths,
    pub settings: AppSettings,
    pub sessions: SessionStore,
    /// Saved commands.
    pub snippets: SnippetStore,
    pub themes: ThemeManager,
    pub state: PersistedState,
    pub workspace: Workspace,
    pub view: ViewState,
    pub toasts: Toasts,
    pub actions: Vec<Action>,
    pub stats: ProcessStats,
    pub chrome: Tokens,
    pub events: EventBus,
    /// Live terminals, keyed by tab id. Dropping one closes its connection.
    pub terminals: HashMap<u64, TerminalSession>,
    /// File managers of SSH / SFTP tabs, keyed by tab id.
    pub file_managers: HashMap<u64, crate::ui::file_manager::FileManager>,
    /// Uploads and downloads of all tabs.
    pub transfers: crate::sftp::transfer::TransferQueue,
    /// Server files open in a local editor.
    pub edits: crate::sftp::edit::Edits,
    /// Watches for the OS screen lock and sleep (when that lock is turned on).
    pub os_lock: Option<crate::utils::os_lock::Watcher>,
    pub known_hosts: KnownHosts,
    /// Saved-password storage (OS store and master-password vault).
    pub credentials: crate::security::Credentials,
    pub egui_ctx: egui::Context,
    /// The system clipboard (worker thread).
    pub clipboard: Clipboard,
    /// Writes settings, sessions and state (worker thread).
    saver: crate::utils::saver::Saver,
    settings_dirty_at: Option<Instant>,
    state_dirty_at: Option<Instant>,
    style_key: Option<StyleKey>,
    closing: bool,
    /// [`Workspace::fingerprint`] last written to `state`.
    pub(crate) workspace_fingerprint: u64,
}

impl RustermXApp {
    pub fn new(cc: &eframe::CreationContext<'_>, boot: Bootstrap) -> Self {
        let mut app = Self::with_context(cc.egui_ctx.clone(), boot);
        app.clipboard = Clipboard::system(cc.egui_ctx.clone(), Display::of(cc));
        app
    }

    /// Builds the app on an egui context; used by [`new`](Self::new) and by
    /// tests, which run frames without a window.
    pub fn with_context(egui_ctx: egui::Context, boot: Bootstrap) -> Self {
        egui_ctx.options_mut(|o| {
            // Ctrl+Plus/Minus are terminal font-size shortcuts, not UI zoom.
            o.zoom_with_keyboard = false;
        });
        let Bootstrap {
            paths,
            settings,
            sessions,
            snippets,
            themes,
            state,
            warnings,
        } = boot;
        let paths_known_hosts = paths.known_hosts_file();
        let edits = crate::sftp::edit::Edits::new(paths.edits_dir(), Some(egui_ctx.clone()));
        let credentials = crate::security::Credentials::new(paths.vault_file());
        let theme = themes
            .get_or_default(settings.terminal.global_theme(settings.appearance.mode))
            .clone();
        let chrome = Tokens::build(&settings.appearance, &theme);
        let font_error =
            crate::ui::fonts::set_terminal_font(&egui_ctx, &settings.terminal.font_family).err();
        let mut app = Self {
            paths,
            settings,
            sessions,
            snippets,
            themes,
            state,
            workspace: Workspace::default(),
            view: ViewState::default(),
            toasts: Toasts::default(),
            actions: Vec::new(),
            stats: ProcessStats::default(),
            chrome,
            events: EventBus::new(Some(egui_ctx.clone())),
            terminals: HashMap::new(),
            file_managers: HashMap::new(),
            transfers: crate::sftp::transfer::TransferQueue::new(Some(egui_ctx.clone())),
            edits,
            os_lock: None,
            known_hosts: KnownHosts::with_user_file(paths_known_hosts),
            credentials,
            egui_ctx: egui_ctx.clone(),
            clipboard: Clipboard::in_memory(egui_ctx.clone()),
            saver: Default::default(),
            settings_dirty_at: None,
            state_dirty_at: None,
            style_key: None,
            closing: false,
            workspace_fingerprint: 0,
        };
        if let Some(dir) = app.edits.left_behind() {
            app.toasts.push_with(
                Level::Warning,
                "Copies of edited server files are left from an earlier run. Changes in them \
                 may not have been sent.",
                Some(dir.display().to_string()),
                vec![crate::ui::toasts::ToastAction::Open(dir)],
            );
        }
        for w in warnings {
            app.toasts.push(Level::Warning, w);
        }
        if let Some(e) = font_error {
            app.notify(
                Level::Warning,
                format!("Terminal font: {e} (using the built-in font)"),
            );
        }
        app.restore_workspace();
        if app.settings.security.lock_on_start && app.credentials.vault.exists() {
            app.lock_window();
            // Unlocking at start also opens the saved passwords.
            app.view.lock.reopen_vault = true;
        }
        app
    }

    // ----- helpers used by views --------------------------------------------

    /// Theme for a tab: hover preview → tab → session → global default.
    pub fn theme_for_tab(&self, tab: Option<&Tab>) -> &TerminalTheme {
        if let Some(h) = self
            .view
            .hover_theme
            .as_deref()
            .and_then(|id| self.themes.get(id))
        {
            return h;
        }
        let session = tab.and_then(|t| match t.kind {
            TabKind::Session(id) => self.sessions.get(id).and_then(|s| s.theme.as_deref()),
            _ => None,
        });
        let tab_override = tab.and_then(|t| t.theme_override.as_deref());
        self.themes.resolve(
            self.settings
                .terminal
                .global_theme(self.settings.appearance.mode),
            session,
            tab_override,
        )
    }

    pub fn mark_settings_dirty(&mut self) {
        self.settings_dirty_at.get_or_insert_with(Instant::now);
    }

    pub fn mark_state_dirty(&mut self) {
        self.state_dirty_at.get_or_insert_with(Instant::now);
    }

    /// Is any connection waiting for the user (host key, password…)?
    pub fn prompt_pending(&self) -> bool {
        self.terminals.values().any(|t| !t.prompts.is_empty())
    }

    pub(crate) fn notify(&mut self, level: Level, msg: impl Into<String>) {
        self.toasts.push(level, msg);
    }

    pub(crate) fn new_session_template(&self, protocol: Protocol, group: String) -> SessionConfig {
        let mut s = SessionConfig::new("", protocol);
        if protocol.is_ssh_based() {
            s.port = self.settings.ssh.default_port;
            s.auth = self.settings.ssh.default_auth;
            s.username = self.settings.ssh.default_username.clone();
            s.connect_timeout_secs = self.settings.ssh.connect_timeout_secs;
            s.keepalive_secs = self.settings.ssh.keepalive_secs;
            s.remote_directory = self.settings.sftp.default_remote_dir.clone();
        } else if protocol.is_ftp_based() {
            s.connect_timeout_secs = self.settings.ftp.connect_timeout_secs;
            s.ftp.verify_tls = self.settings.ftp.verify_tls;
            s.ftp.passive =
                self.settings.ftp.default_mode == crate::core::settings::FtpMode::Passive;
        }
        s.terminal_type = self.settings.terminal.default_terminal_type.clone();
        s.group = group;
        s
    }

    // ----- per-frame plumbing ----------------------------------------------

    fn drain_events(&mut self) {
        for ev in self.events.drain(64) {
            match ev {
                AppEvent::Notify { level, message } => self.toasts.push(level, message),
            }
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let cmd = Modifiers::COMMAND;
        let cmd_shift = Modifiers::COMMAND | Modifiers::SHIFT;
        let fire = |m: Modifiers, k: Key| {
            ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(m, k)))
        };
        // While a terminal has keyboard focus, plain Ctrl+letter combinations
        // belong to the remote program (Ctrl+K, Ctrl+N, Ctrl+B… are shell
        // keys). Only Ctrl+Shift, Ctrl+Tab and font-size shortcuts stay global.
        // Ctrl+W (delete word) and Ctrl+2…8 (legacy control codes) also
        // belong to the terminal, so tab keys use Ctrl+Shift there.
        // On macOS these are Cmd keys, which no terminal program uses.
        let mac = cfg!(target_os = "macos");
        let in_terminal = self.view.terminal_focused && !mac;
        let mut out = Vec::new();
        if mac {
            let ctrl_cmd = Modifiers {
                ctrl: true,
                ..Modifiers::MAC_CMD
            };
            if fire(ctrl_cmd, Key::F) {
                out.push(Action::ToggleFullscreen);
            }
        }
        if fire(cmd_shift, Key::T) || (mac && fire(cmd, Key::T)) {
            out.push(Action::NewTab);
        }
        if fire(cmd_shift, Key::W) || (!in_terminal && fire(cmd, Key::W)) {
            out.push(Action::CloseActiveTab);
        }
        if fire(cmd_shift, Key::R) {
            out.push(Action::ReopenClosedTab);
        }
        if fire(cmd_shift, Key::D) {
            if let Some(id) = self.workspace.active_id() {
                out.push(Action::DuplicateTab(id));
            }
        }
        if fire(cmd_shift, Key::H) {
            if let Some(id) = self.workspace.active_id() {
                out.push(Action::HideTab(id));
            }
        }
        if fire(cmd_shift, Key::P) {
            out.push(Action::OpenTabSwitcher);
        }
        if fire(cmd_shift, Key::O) {
            out.push(Action::FocusOtherPane);
        }
        if fire(Modifiers::NONE, Key::F11) {
            out.push(Action::ToggleFullscreen);
        }
        if fire(cmd_shift, Key::L) {
            out.push(Action::LockNow);
        }
        if !in_terminal {
            const DIGITS: [Key; 9] = [
                Key::Num1,
                Key::Num2,
                Key::Num3,
                Key::Num4,
                Key::Num5,
                Key::Num6,
                Key::Num7,
                Key::Num8,
                Key::Num9,
            ];
            for (n, key) in DIGITS.into_iter().enumerate() {
                if fire(cmd, key) {
                    // Ctrl+9 is the last tab, as in browsers.
                    out.push(Action::ActivatePosition(if n == 8 {
                        usize::MAX
                    } else {
                        n
                    }));
                }
            }
        }
        if fire(cmd_shift, Key::F) || (!in_terminal && fire(cmd, Key::F)) {
            if let Some(id) = self.workspace.active().map(|t| t.id) {
                out.push(Action::Find(id));
            }
        }
        if fire(cmd_shift, Key::E) {
            if let Some(id) = self.workspace.active().map(|t| t.id) {
                out.push(Action::ToggleFiles(id));
            }
        }
        if fire(Modifiers::CTRL | Modifiers::SHIFT, Key::Tab) {
            out.push(Action::PrevTab);
        }
        if fire(Modifiers::CTRL, Key::Tab) {
            out.push(Action::NextTab);
        }
        if !in_terminal && fire(cmd, Key::K) {
            out.push(Action::OpenTabSwitcher);
        }
        if !in_terminal && fire(cmd, Key::N) {
            out.push(Action::NewSession {
                protocol: Protocol::Ssh,
                group: String::new(),
            });
        }
        if !in_terminal && fire(cmd, Key::Comma) {
            out.push(Action::OpenSettings);
        }
        if self.settings.terminal.zoom.keyboard {
            if fire(cmd, Key::Plus) || fire(cmd, Key::Equals) || fire(cmd_shift, Key::Equals) {
                out.push(Action::Zoom {
                    tab: None,
                    steps: 1.0,
                });
            }
            if fire(cmd, Key::Minus) {
                out.push(Action::Zoom {
                    tab: None,
                    steps: -1.0,
                });
            }
            if fire(cmd, Key::Num0) {
                out.push(Action::ResetZoom(None));
            }
        }
        if !in_terminal && fire(cmd, Key::B) {
            out.push(Action::TogglePanel(Panel::Sidebar));
        }
        if self.view.dialog.is_none() && !self.prompt_pending() {
            self.actions.extend(out);
        }
    }

    fn update_style(&mut self, ctx: &egui::Context) {
        let tab = self.workspace.active().cloned();
        let theme = self.theme_for_tab(tab.as_ref()).clone();
        self.chrome = Tokens::build(&self.settings.appearance, &theme);
        let key = style::style_key(self.chrome, &self.settings.appearance);
        if self.style_key != Some(key) {
            style::apply(ctx, &self.chrome, &self.settings.appearance);
            self.style_key = Some(key);
        }
    }

    fn persist(&mut self, ctx: &egui::Context, force: bool) {
        // Files are written on a background thread; see `utils::saver`.
        for e in self.saver.errors() {
            self.notify(Level::Error, format!("Could not save: {e}"));
        }
        if self.sessions.is_dirty() {
            match self.sessions.take_unsaved() {
                Ok(Some((path, text))) => self.saver.save(path, text),
                Ok(None) => {}
                Err(e) => self.notify(Level::Error, format!("Could not save sessions: {e:#}")),
            }
        }
        match self.snippets.take_unsaved() {
            Some(Ok(text)) => self
                .saver
                .save(snippets::file_in(&self.paths.config_dir), text),
            Some(Err(e)) => self.notify(Level::Error, format!("Could not save snippets: {e}")),
            None => {}
        }
        let due = |t: Option<Instant>| t.is_some_and(|t| force || t.elapsed() >= SAVE_DEBOUNCE);
        if due(self.settings_dirty_at) {
            self.settings_dirty_at = None;
            match self.settings.to_text() {
                Ok(text) => self.saver.save(self.paths.settings_file(), text),
                Err(e) => self.notify(Level::Error, format!("Could not save settings: {e:#}")),
            }
        }
        if due(self.state_dirty_at) {
            self.state_dirty_at = None;
            match self.state.to_text() {
                Ok(text) => self.saver.save(self.paths.state_file(), text),
                Err(e) => tracing::warn!("could not save UI state: {e:#}"),
            }
        }
        if self.settings_dirty_at.is_some() || self.state_dirty_at.is_some() {
            ctx.request_repaint_after(SAVE_DEBOUNCE);
        }
    }

    fn on_close(&mut self, ctx: &egui::Context) {
        if self.closing {
            return;
        }
        self.closing = true;
        if let Some(r) = ctx.input(|i| i.viewport().inner_rect) {
            self.state.window = Some([r.width(), r.height()]);
            self.mark_state_dirty();
        }
        self.sync_workspace_state();
        self.persist(ctx, true);
        self.saver.finish();
        self.shutdown_connections();
        tracing::info!("shutdown complete");
    }

    /// Releases network resources on exit: cancels transfers (their tasks
    /// delete partial files), closes session logs and connections politely
    /// (SSH disconnect, FTP QUIT) and wipes the vault key from memory.
    fn shutdown_connections(&mut self) {
        // Copies the server has are deleted, the others stay for next time.
        for id in self.edits.items.iter().map(|e| e.id).collect::<Vec<_>>() {
            self.edits.stop(id);
        }
        self.transfers.cancel_all();
        for t in self.terminals.values_mut() {
            t.stop_log();
            t.disconnect();
        }
        self.credentials.vault.lock();
        // Give cancelled transfers a moment to clean up before the process
        // ends (bounded, so quitting never hangs).
        let deadline = Instant::now() + Duration::from_millis(800);
        while Instant::now() < deadline
            && self
                .transfers
                .jobs
                .iter()
                .any(|j| j.state == crate::sftp::transfer::JobState::Running)
        {
            self.transfers.poll();
            std::thread::sleep(Duration::from_millis(20));
        }
        crate::ssh::resume::wait_until_ended();
    }

    // ----- actions ---------------------------------------------------------

    fn process_actions(&mut self) {
        let actions = std::mem::take(&mut self.actions);
        for a in actions {
            self.apply(a);
        }
    }

    fn apply(&mut self, action: Action) {
        match action {
            Action::NewSession { protocol, group } => {
                let s = self.new_session_template(protocol, group);
                self.view.dialog =
                    Some(Dialog::SessionEditor(Box::new(SessionEditor::new(s, true))));
            }
            Action::EditSession(id) => {
                if let Some(s) = self.sessions.get(id) {
                    self.view.dialog = Some(Dialog::SessionEditor(Box::new(SessionEditor::new(
                        s.clone(),
                        false,
                    ))));
                }
            }
            Action::SaveSession(cfg) => {
                let id = cfg.id;
                let name = cfg.name.clone();
                if self.sessions.contains(id) {
                    self.sessions.update(*cfg);
                    self.update_forwards(id);
                    self.notify(Level::Success, format!("Saved “{name}”"));
                } else {
                    let id = self.sessions.add(*cfg);
                    self.view.selected_session = Some(id);
                    self.notify(Level::Success, format!("Created “{name}”"));
                }
            }
            // Opening a session connects it in a new tab; every open makes a
            // new, independent connection.
            Action::OpenSession(id) => self.open_session_in(id, None),
            Action::Connect(tab_id) => self.connect_tab(tab_id),
            Action::Disconnect(tab_id) => self.disconnect_tab(tab_id),
            Action::ForgetHostKeyAndReconnect(tab_id) => self.forget_host_key_and_reconnect(tab_id),
            Action::OpenLocalShell => self.open_local_shell_in(None),
            Action::ToggleFiles(tab_id) => self.toggle_file_manager(tab_id),
            Action::Find(tab_id) => self.open_find(tab_id),
            Action::ClearTerminal(tab_id) => self.clear_terminal(tab_id),
            Action::ClearScrollback(tab_id) => self.clear_scrollback(tab_id),
            Action::SaveTerminalOutput(tab_id) => self.save_terminal_output(tab_id),
            Action::ToggleSessionLog(tab_id) => self.toggle_session_log(tab_id),
            Action::ConfirmQuit => {
                self.view.quit_confirmed = true;
                self.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Action::DuplicateSession(id) => {
                if let Some(new) = self.sessions.duplicate(id) {
                    self.view.selected_session = Some(new);
                    self.notify(Level::Success, "Session duplicated");
                }
            }
            Action::RequestDeleteSession(id) => {
                if let Some(s) = self.sessions.get(id) {
                    self.view.dialog = Some(Dialog::ConfirmDeleteSession {
                        id,
                        name: s.name.clone(),
                    });
                }
            }
            Action::DeleteSession(id) => {
                self.forget_session_secrets(id);
                if let Some(s) = self.sessions.remove(id) {
                    self.workspace.close_session_tabs(id);
                    self.state.forget(id);
                    self.mark_state_dirty();
                    if self.view.selected_session == Some(id) {
                        self.view.selected_session = None;
                    }
                    self.notify(Level::Info, format!("Deleted “{}”", s.name));
                }
            }
            Action::RequestRenameSession(id) => {
                if let Some(s) = self.sessions.get(id) {
                    self.view.dialog = Some(Dialog::RenameSession {
                        id,
                        name: s.name.clone(),
                    });
                }
            }
            Action::RenameSession(id, name) => {
                self.sessions.rename(id, &name);
            }
            Action::ToggleFavorite(id) => {
                self.sessions.toggle_favorite(id);
            }
            Action::MoveSession(id, group) => {
                if self.sessions.get(id).is_some_and(|s| s.group != group) {
                    self.sessions.set_group(id, &group);
                    let label = if group.is_empty() {
                        "the top level".to_string()
                    } else {
                        format!("“{group}”")
                    };
                    self.notify(Level::Info, format!("Moved to {label}"));
                }
            }
            Action::RequestNewGroup(parent) => {
                self.view.dialog = Some(Dialog::NewGroup {
                    parent,
                    name: String::new(),
                });
            }
            Action::CreateGroup(path) => {
                if self.sessions.add_group(&path).is_none() {
                    self.notify(Level::Warning, "Group name cannot be empty");
                }
            }
            Action::RequestRenameGroup(path) => {
                self.view.dialog = Some(Dialog::RenameGroup {
                    name: path.clone(),
                    old: path,
                });
            }
            Action::RenameGroup(old, new) => {
                if !self.sessions.rename_group(&old, &new) {
                    self.notify(Level::Warning, "That group name is not valid here");
                }
            }
            Action::RequestDeleteGroup(path) => {
                let count = self.sessions.count_within(&path);
                self.view.dialog = Some(Dialog::ConfirmDeleteGroup { path, count });
            }
            Action::DeleteGroup(path) => {
                self.sessions.delete_group(&path);
            }
            Action::OpenWelcome => {
                self.workspace.open(TabKind::Welcome);
            }
            Action::OpenSettings => {
                self.workspace.open(TabKind::Settings);
            }
            Action::OpenThemes => {
                self.workspace.open(TabKind::Themes);
            }
            a @ (Action::NewTab
            | Action::OpenSessionIn { .. }
            | Action::OpenLocalShellIn(_)
            | Action::QuickConnect { .. }
            | Action::DuplicateTab(_)
            | Action::ReopenClosedTab
            | Action::ActivateTab(_)
            | Action::ActivatePosition(_)
            | Action::CloseTab(_)
            | Action::CloseActiveTab
            | Action::RequestCloseTabs(_)
            | Action::RequestCloseOthers(_)
            | Action::RequestCloseRight(_)
            | Action::RequestReconnect(_)
            | Action::CloseTabs(_)
            | Action::HideTab(_)
            | Action::ShowTabs(_)
            | Action::ShowAllTabs
            | Action::ManageHiddenTabs
            | Action::OpenTabSwitcher
            | Action::MoveTab { .. }
            | Action::SetPinned(..)
            | Action::RequestRenameTab(_)
            | Action::RenameTab(..)
            | Action::CopyConnectionDetails(_)
            | Action::NextTab
            | Action::PrevTab
            | Action::SetSplit(_)
            | Action::OpenInSplit(..)
            | Action::FocusOtherPane
            | Action::ClosePane(_)
            | Action::ToggleMaximizePane
            | Action::ResetLayout
            | Action::RestoreDefaultLayout
            | Action::TogglePanel(_)
            | Action::ToggleFullscreen
            | Action::Zoom { .. }
            | Action::ResetZoom(_)) => self.apply_workspace(a),
            Action::SetGlobalTheme(id) => {
                let follow = id == crate::core::settings::FOLLOW_INTERFACE_THEME;
                if follow || self.themes.get(&id).is_some() {
                    let mode = self.settings.appearance.mode;
                    *self.settings.terminal.global_theme_mut(mode) = id;
                    self.mark_settings_dirty();
                }
            }
            Action::SetTabTheme(tab_id, theme) => {
                if let Some(t) = self.workspace.tab_mut_by_id(tab_id) {
                    t.theme_override = theme;
                }
            }
            Action::SetGlobalFont(family) => {
                if let Err(e) = crate::ui::fonts::set_terminal_font(&self.egui_ctx, &family) {
                    self.notify(Level::Error, format!("Terminal font: {e}"));
                } else {
                    self.settings.terminal.font_family = family;
                    self.mark_settings_dirty();
                }
            }
            Action::SetGlobalFontSize(size) => {
                let size = size.clamp(
                    crate::core::settings::MIN_FONT_SIZE,
                    crate::core::settings::MAX_FONT_SIZE,
                );
                self.set_default_font_size(size);
            }
            Action::SetSessionFont(sid, family) => {
                if let Some(mut cfg) = self.sessions.get(sid).cloned() {
                    cfg.font_family = family;
                    self.sessions.update(cfg);
                }
            }
            Action::SetSessionFontSize(sid, size) => {
                if let Some(mut cfg) = self.sessions.get(sid).cloned() {
                    cfg.font_size = size.map(|s| {
                        s.clamp(
                            crate::core::settings::MIN_FONT_SIZE,
                            crate::core::settings::MAX_FONT_SIZE,
                        )
                    });
                    self.sessions.update(cfg);
                    // Show the new size here at once.
                    let ids: Vec<u64> = self.workspace.tabs().iter().map(|t| t.id).collect();
                    for id in ids {
                        if let Some(t) = self.workspace.tab_mut_by_id(id) {
                            if t.kind == TabKind::Session(sid) {
                                t.font_size = None;
                            }
                        }
                    }
                }
            }
            Action::SetSessionTheme(sid, theme) => {
                if let Some(mut cfg) = self.sessions.get(sid).cloned() {
                    cfg.theme = theme;
                    self.sessions.update(cfg);
                }
            }
            Action::SaveTabThemeToSession(tab_id) => {
                let Some(tab) = self.workspace.get(tab_id).cloned() else {
                    return;
                };
                let TabKind::Session(sid) = tab.kind else {
                    return;
                };
                if let Some(mut cfg) = self.sessions.get(sid).cloned() {
                    cfg.theme = tab.theme_override.clone();
                    let name = cfg.name.clone();
                    self.sessions.update(cfg);
                    if let Some(t) = self.workspace.tab_mut_by_id(tab_id) {
                        t.theme_override = None;
                    }
                    self.notify(Level::Success, format!("Theme saved for “{name}”"));
                }
            }
            Action::SaveCustomTheme(theme) => match self.themes.save_custom(*theme) {
                Ok(id) => {
                    let name = self
                        .themes
                        .get(&id)
                        .map(|t| t.name.clone())
                        .unwrap_or_default();
                    self.view.gallery_selected = Some(id.clone());
                    self.view.theme_draft = self.themes.get(&id).cloned();
                    self.notify(Level::Success, format!("Theme “{name}” saved"));
                }
                Err(e) => self.notify(Level::Error, format!("Could not save theme: {e}")),
            },
            Action::DeleteCustomTheme(id) => match self.themes.delete_custom(&id) {
                Ok(()) => {
                    if self.settings.terminal.default_theme == id {
                        self.settings.terminal.default_theme = DEFAULT_THEME_ID.into();
                        self.mark_settings_dirty();
                    }
                    if self.settings.terminal.default_light_theme == id {
                        self.settings.terminal.default_light_theme =
                            crate::themes::manager::DEFAULT_LIGHT_THEME_ID.into();
                        self.mark_settings_dirty();
                    }
                    self.view.gallery_selected = None;
                    self.view.theme_draft = None;
                    self.notify(Level::Info, "Theme deleted");
                }
                Err(e) => self.notify(Level::Error, format!("Could not delete theme: {e}")),
            },
            Action::ImportThemeFile => {
                self.pick_path(
                    |d| {
                        d.set_title("Import terminal theme")
                            .add_filter("Theme JSON", &["json"])
                            .pick_file()
                    },
                    |app, path| match app.themes.import_file(&path) {
                        Ok(id) => {
                            app.view.gallery_selected = Some(id.clone());
                            app.view.theme_draft = None;
                            app.workspace.open(TabKind::Themes);
                            app.notify(Level::Success, "Theme imported");
                        }
                        Err(e) => app.notify(Level::Error, format!("Theme import failed: {e}")),
                    },
                );
            }
            Action::ExportTheme(id) => {
                let name = self
                    .themes
                    .get(&id)
                    .map(|t| t.name.clone())
                    .unwrap_or_default();
                self.pick_path(
                    move |d| {
                        d.set_title("Export terminal theme")
                            .add_filter("Theme JSON", &["json"])
                            .set_file_name(format!(
                                "{}.json",
                                crate::themes::palette::slugify(&name)
                            ))
                            .save_file()
                    },
                    move |app, path| match app.themes.export_to(&id, &path) {
                        Ok(()) => {
                            app.notify(Level::Success, format!("Exported to {}", path.display()))
                        }
                        Err(e) => app.notify(Level::Error, format!("Theme export failed: {e}")),
                    },
                );
            }
            Action::ImportBackup => self.import_backup(),
            Action::ImportWindTermFolder => self.import_windterm_folder(),
            Action::ImportSshConfig => self.import_ssh_config(),
            Action::ImportMobaXterm => self.import_mobaxterm(),
            Action::ImportTermius => self.import_termius(),
            Action::EditForwards(id) => {
                if let Some(s) = self.sessions.get(id) {
                    self.view.dialog = Some(Dialog::SessionEditor(Box::new(
                        SessionEditor::forwards_of(s.clone()),
                    )));
                }
            }
            Action::OpenKeyDialog(p) => {
                self.view.key_dialog = Some(crate::ui::key_dialog::KeyDialog::new(p));
            }
            Action::UseSnippet(id) => self.use_snippet(id),
            Action::ManageSnippets => self.view.snippets = Some(Default::default()),
            Action::NewSnippet(command) => {
                self.view.snippets = Some(crate::ui::snippets_view::Manager::with_command(command));
            }
            Action::ConfirmImport(bundle, opts) => {
                let mut report =
                    exporter::apply_import(&mut self.sessions, &mut self.themes, *bundle, opts);
                self.store_imported_secrets(std::mem::take(&mut report.secrets));
                if let Some(s) = report.settings.clone() {
                    self.settings = s;
                    self.mark_settings_dirty();
                }
                self.notify(Level::Success, report.summary());
            }
            Action::RequestExport(selection) => {
                self.view.dialog = Some(Dialog::ExportOptions {
                    selection,
                    include_themes: !self.themes.custom().is_empty(),
                    include_settings: false,
                    secure: Default::default(),
                });
            }
            Action::Export {
                selection,
                include_themes,
                include_settings,
                passphrase,
            } => self.export(selection, include_themes, include_settings, passphrase),
            Action::LockNow => self.lock_now(),
            Action::ChoosePath(target) => self.choose_path(target),
            Action::ForgetSavedSecrets(ids) => {
                for id in &ids {
                    self.forget_session_secrets(*id);
                }
                self.notify(
                    Level::Info,
                    format!("Saved passwords of {} session(s) removed", ids.len()),
                );
            }
            Action::FocusSearch => {
                self.settings.appearance.show_sidebar = true;
                self.view.focus_search = true;
            }
            Action::ToggleDiagnostics => self.view.show_diagnostics = !self.view.show_diagnostics,
            Action::ShowAbout => self.view.dialog = Some(Dialog::About),
            Action::Notify(level, msg) => self.notify(level, msg),
        }
    }

    /// Imports a RustermX backup (plain or encrypted) or a session file of
    /// WindTerm, MobaXterm or Termius; the format is detected from the
    /// content, not the file name.
    fn import_backup(&mut self) {
        self.pick_path(
            |d| {
                d.set_title("Import sessions")
                    .add_filter(
                        "Backups and session files",
                        // "nxbackup": written before the application was renamed.
                        &[
                            "json",
                            "rxbackup",
                            "nxbackup",
                            "sessions",
                            "mxtsessions",
                            "moba",
                            "ini",
                            "csv",
                        ],
                    )
                    .add_filter("All files", &["*"])
                    .pick_file()
            },
            |app, path| app.import_backup_file(path),
        );
    }

    fn import_backup_file(&mut self, path: std::path::PathBuf) {
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let bytes = match std::fs::read(&path) {
            Ok(b) if b.len() as u64 > 32 * 1024 * 1024 => {
                self.notify(
                    Level::Error,
                    "Import failed: the file is too large.".to_string(),
                );
                return;
            }
            Ok(b) => b,
            Err(e) => {
                self.notify(Level::Error, format!("Import failed: {e}"));
                return;
            }
        };
        if exporter::is_encrypted(&bytes) {
            self.view.vault_dialog = Some(crate::ui::security_view::VaultDialog::DecryptImport {
                data: bytes,
                file_name,
                passphrase: Default::default(),
                error: None,
            });
            return;
        }
        use crate::session::importers::{mobaxterm, termius};
        let text = mobaxterm::decode(&bytes);
        use crate::session::importers::{self, json::parse_lenient, SourceFormat};
        let format = parse_lenient(&text)
            .map(|v| importers::detect(&v))
            .unwrap_or(SourceFormat::Unknown);
        match format {
            SourceFormat::WindTerm => return self.import_windterm(&path),
            SourceFormat::Unknown if mobaxterm::looks_like_mobaxterm(&text) => {
                return self.read_mobaxterm(&path);
            }
            SourceFormat::Unknown if termius::looks_like_csv(&text) => {
                return self.read_termius(&path);
            }
            SourceFormat::Unknown if importers::ssh_config::looks_like_ssh_config(&text) => {
                return self.read_ssh_config(&path);
            }
            SourceFormat::Unknown if parse_lenient(&text).is_ok() => {
                self.notify(
                    Level::Error,
                    "Import failed: this is not a RustermX backup, a WindTerm, MobaXterm or \
                     Termius session file or an SSH configuration."
                        .to_string(),
                );
                return;
            }
            _ => {}
        }
        match exporter::parse_export(&text) {
            Ok(bundle) => self.open_import_preview(file_name, bundle),
            Err(e) => self.notify(Level::Error, format!("Import failed: {e}")),
        }
    }

    /// Shows what a backup contains before importing it.
    pub fn open_import_preview(&mut self, file_name: String, bundle: exporter::ExportBundle) {
        let duplicates = exporter::duplicate_flags(&self.sessions, &bundle);
        self.view.dialog = Some(Dialog::ImportPreview(Box::new(dialogs::ImportPreview {
            file_name,
            duplicates,
            bundle,
            opts: Default::default(),
        })));
    }

    fn import_windterm_folder(&mut self) {
        self.pick_path(
            |d| {
                d.set_title("Import WindTerm sessions: choose the WindTerm or profile folder")
                    .pick_folder()
            },
            |app, dir| app.import_windterm(&dir),
        );
    }

    fn import_mobaxterm(&mut self) {
        let ini = crate::session::importers::mobaxterm::default_path();
        self.pick_path(
            move |d| {
                let d = d
                    .set_title("Import MobaXterm sessions: MobaXterm.ini or an exported file")
                    .add_filter("MobaXterm sessions", &["mxtsessions", "ini", "moba"])
                    .add_filter("All files", &["*"]);
                match ini.as_deref().and_then(|p| p.parent()) {
                    Some(dir) => d.set_directory(dir).set_file_name("MobaXterm.ini"),
                    None => d,
                }
                .pick_file()
            },
            |app, path| app.read_mobaxterm(&path),
        );
    }

    fn import_termius(&mut self) {
        self.pick_path(
            |d| {
                d.set_title("Import Termius hosts (CSV)")
                    .add_filter("Host list", &["csv", "tsv", "txt"])
                    .add_filter("All files", &["*"])
                    .pick_file()
            },
            |app, path| app.read_termius(&path),
        );
    }

    /// Reads MobaXterm sessions and opens the preview.
    pub fn read_mobaxterm(&mut self, path: &std::path::Path) {
        match crate::session::importers::mobaxterm::load(path) {
            Ok(mut import) => {
                import.mark_duplicates(&self.sessions);
                self.view.dialog = Some(Dialog::WindTermImport(Box::new(
                    crate::ui::windterm_import::WindTermPreview::mobaxterm(import),
                )));
            }
            Err(e) => self.notify(Level::Error, format!("MobaXterm import failed: {e}")),
        }
    }

    /// Reads a Termius host list and opens the preview.
    pub fn read_termius(&mut self, path: &std::path::Path) {
        match crate::session::importers::termius::load(path) {
            Ok(mut import) => {
                import.mark_duplicates(&self.sessions);
                self.view.dialog = Some(Dialog::WindTermImport(Box::new(
                    crate::ui::windterm_import::WindTermPreview::termius(import),
                )));
            }
            Err(e) => self.notify(Level::Error, format!("Termius import failed: {e}")),
        }
    }

    fn import_ssh_config(&mut self) {
        match crate::session::importers::ssh_config::default_path() {
            Some(p) => self.read_ssh_config(&p),
            None => self.pick_path(
                |d| {
                    d.set_title("Import an SSH configuration (there is no ~/.ssh/config here)")
                        .pick_file()
                },
                |app, path| app.read_ssh_config(&path),
            ),
        }
    }

    /// Reads an OpenSSH client configuration and opens the preview.
    fn read_ssh_config(&mut self, path: &std::path::Path) {
        match crate::session::importers::ssh_config::load(path) {
            Ok(mut import) => {
                import.mark_duplicates(&self.sessions);
                self.view.dialog = Some(Dialog::WindTermImport(Box::new(
                    crate::ui::windterm_import::WindTermPreview::ssh_config(import),
                )));
            }
            Err(e) => self.notify(Level::Error, format!("SSH config import failed: {e}")),
        }
    }

    /// Reads WindTerm sessions from a file or folder and opens the preview.
    fn import_windterm(&mut self, path: &std::path::Path) {
        use crate::session::importers::windterm;
        match windterm::load(path) {
            Ok(mut import) => {
                import.mark_duplicates(&self.sessions);
                self.view.dialog = Some(Dialog::WindTermImport(Box::new(
                    crate::ui::windterm_import::WindTermPreview::new(import),
                )));
            }
            Err(e) => self.notify(Level::Error, format!("WindTerm import failed: {e}")),
        }
    }

    fn export(
        &mut self,
        selection: ExportSelection,
        include_themes: bool,
        include_settings: bool,
        passphrase: Option<zeroize::Zeroizing<String>>,
    ) {
        let (ext, filter) = if passphrase.is_some() {
            ("rxbackup", "Encrypted RustermX backup")
        } else {
            ("json", "RustermX backup")
        };
        let default_name = match &selection {
            ExportSelection::Group(g) => format!(
                "rustermx-{}.{ext}",
                crate::themes::palette::slugify(crate::core::session::group_leaf(g))
            ),
            _ => format!("rustermx-backup.{ext}"),
        };
        // A locked store is reported before asking for a file.
        let read_secrets = match &passphrase {
            Some(_) => {
                let ids = dialogs::selection_ids(&self.sessions, &selection);
                match self.export_secret_reader(&ids) {
                    Ok(r) => Some(r),
                    Err(e) => {
                        self.notify(Level::Error, format!("Export failed: {e}"));
                        return;
                    }
                }
            }
            None => None,
        };
        let themes: Vec<TerminalTheme> = if include_themes {
            self.themes.custom().to_vec()
        } else {
            Vec::new()
        };
        let settings = include_settings.then_some(&self.settings);
        let mut bundle = exporter::build_export(&self.sessions, &selection, &themes, settings);
        let n = bundle.sessions.len();
        // Reading secrets, deriving the key and writing happen off the UI thread.
        let write = move |path: &std::path::Path| -> Result<String, String> {
            match (passphrase, read_secrets) {
                (Some(pass), Some(read)) => {
                    let secrets = read()?;
                    let saved = secrets.len();
                    bundle.secrets = secrets;
                    let data = exporter::seal_export(&bundle, &pass, Default::default())
                        .map_err(|e| e.to_string())?;
                    crate::utils::fs::write_atomic(path, &data).map_err(|e| format!("{e:#}"))?;
                    Ok(format!(" (encrypted, {saved} saved password(s) included)"))
                }
                _ => exporter::write_export(&bundle, path)
                    .map(|()| String::new())
                    .map_err(|e| e.to_string()),
            }
        };
        self.pick_path(
            move |d| {
                d.set_title("Export sessions")
                    .add_filter(filter, &[ext])
                    .set_file_name(default_name)
                    .save_file()
            },
            move |app, path| {
                let shown = path.display().to_string();
                app.in_background(
                    move || write(&path),
                    move |app, r| match r {
                        Some(Ok(extra)) => app.notify(
                            Level::Success,
                            format!("Exported {n} session(s) to {shown}{extra}"),
                        ),
                        Some(Err(e)) => app.notify(Level::Error, format!("Export failed: {e}")),
                        None => app.notify(Level::Error, "Export failed."),
                    },
                );
            },
        );
    }

    /// The session being edited in the session editor, if it is open.
    pub(crate) fn edited_session(&mut self) -> Option<&mut SessionConfig> {
        match &mut self.view.dialog {
            Some(Dialog::SessionEditor(ed)) => Some(&mut ed.draft),
            _ => None,
        }
    }
}

impl RustermXApp {
    /// One frame of the whole window. `eframe` calls it through
    /// [`eframe::App::ui`]; tests call it directly on a headless context.
    pub fn run_frame(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if self.view.startup_time.is_none() {
            self.view.startup_time = crate::STARTED.get().map(|t| t.elapsed());
            if let Some(t) = self.view.startup_time {
                tracing::info!("first frame after {} ms", t.as_millis());
            }
        }
        let _frame = perf::span("frame");
        self.drain_events();
        {
            let _s = perf::span("terminal events");
            self.poll_terminals();
        }
        self.poll_vault_work();
        if !self.view.lock.locked {
            self.poll_background();
        }
        self.poll_clipboard();
        self.poll_transfers();
        self.poll_edits();
        self.check_idle_lock(&ctx);
        let native = self.settings.general.native_frame();
        crate::ui::titlebar::sync_decorations(&ctx, native, &mut self.view.decorations_applied);
        if !native {
            crate::ui::titlebar::resize_edges(&ctx);
        }
        #[cfg(target_os = "macos")]
        mac_keys(&ctx);
        let locked = self.view.lock.locked;
        if self.view.lock.title_locked != Some(locked) {
            self.view.lock.title_locked = Some(locked);
            let title = if locked {
                format!("{} — Locked", crate::APP_NAME)
            } else {
                crate::APP_NAME.to_string()
            };
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
        }
        if locked {
            // Nothing of the workspace is drawn (no terminal can take the
            // keyboard); connections keep running.
            self.view.terminal_focused = false;
            self.view.popups.clear();
            crate::ui::security_view::lock_screen(&ctx, self);
        } else {
            self.handle_shortcuts(&ctx);
            // Re-established by the focused terminal widget during this frame.
            self.view.terminal_focused = false;
            // The hover preview is re-established each frame by the picker; the
            // theme hovered last frame is drawn this frame, by everything.
            let preview = self.view.hover_theme_next.take();
            if preview != self.view.hover_theme {
                ctx.request_repaint();
            }
            self.view.hover_theme = preview;
            let font_preview = self.view.hover_font_next.take();
            if font_preview != self.view.hover_font {
                ctx.request_repaint();
            }
            self.view.hover_font = font_preview;
            self.update_style(&ctx);

            let modal = self.view.dialog.is_some()
                || self.view.vault_dialog.is_some()
                || self.prompt_pending()
                || self.view.hidden_tabs.is_some()
                || self.view.tab_switcher.is_some()
                || self.view.paste_prompt.is_some()
                || self.view.snippets.is_some()
                || self.view.key_dialog.is_some()
                || self.view.snippet_fill.is_some();
            crate::ui::menu_bar::show(ui, self, modal);
            if self.settings.appearance.show_toolbar {
                toolbar::show(ui, self, modal);
            }
            if self.settings.appearance.show_status_bar {
                statusbar::show(ui, self, modal);
            }
            sidebar::show(ui, self, modal);
            tabs::show(ui, self, modal);

            dialogs::show(&ctx, self);
            crate::ui::tab_dialogs::show(&ctx, self);
            crate::ui::clipboard_ops::paste_dialog(&ctx, self);
            crate::ui::snippets_view::show(&ctx, self);
            crate::ui::key_dialog::show(&ctx, self);
            crate::ui::security_view::show(&ctx, self);
            if self.view.vault_dialog.is_none() {
                conn_prompt::show(&ctx, self);
            }
            diagnostics::show(&ctx, self);
            crate::ui::transfers_view::window(&ctx, self);
            crate::ui::edits_view::window(&ctx, self);
            self.route_dropped_files(&ctx);
            self.file_drop_hint(&ctx);
            let chrome = self.chrome;
            for a in self.toasts.show(&ctx, &chrome) {
                if let crate::ui::toasts::ToastAction::ShowTab(id) = a {
                    self.actions.push(Action::ActivateTab(id));
                } else if let Err(e) = a.run() {
                    self.toasts.push(Level::Error, e);
                }
            }
            self.view.popups.run(&ctx, &[crate::ui::toasts::area_id()]);
        }

        {
            let _s = perf::span("actions");
            self.process_actions();
        }
        self.prune_terminals();
        self.sync_workspace_state();
        {
            let _s = perf::span("saving");
            self.persist(&ctx, false);
        }
        self.collect_copies(&ctx);

        if ctx.input(|i| i.viewport().close_requested()) {
            let open = self.open_connection_count();
            if open > 0
                && self.settings.general.confirm_close_with_connections
                && !self.view.quit_confirmed
                && !locked
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                if self.view.dialog.is_none() {
                    self.view.dialog = Some(Dialog::ConfirmQuit { open });
                }
            } else {
                self.on_close(&ctx);
            }
        }
    }
}

impl eframe::App for RustermXApp {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.clipboard_keys(ctx, raw);
    }

    /// Also called while the window is minimized or covered, when `ui` is
    /// not: connections, transfers and notifications go on.
    fn logic(&mut self, _ctx: &egui::Context, frame: &mut eframe::Frame) {
        if self.view.window.is_none() {
            self.view.window = crate::utils::notify::window(frame);
        }
        self.poll_terminals();
        self.poll_transfers();
        self.poll_edits();
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.view.frame_cpu_ms = frame.info().cpu_usage.map(|s| s * 1000.0);
        let hide = self.settings.general.hide_from_capture;
        if crate::utils::capture::SUPPORTED && self.view.capture_applied != Some(hide) {
            if !crate::utils::capture::set(frame, hide) && hide {
                self.notify(
                    Level::Warning,
                    "This version of Windows cannot hide the window from screen captures.",
                );
            }
            self.view.capture_applied = Some(hide);
        }
        self.run_frame(ui);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Last-chance save in case the close request was not observed.
        if !self.closing {
            self.saver.finish();
            if self.sessions.is_dirty() {
                let _ = self.sessions.save();
            }
            let _ = self.settings.save(&self.paths.settings_file());
            let _ = self.state.save(&self.paths.state_file());
        }
    }
}

/// What the menu of a Mac application does: quit, minimise, hide.
#[cfg(target_os = "macos")]
fn mac_keys(ctx: &egui::Context) {
    use egui::ViewportCommand;
    let fire = |k: Key| {
        ctx.input_mut(|i| {
            // Exactly Cmd: Cmd+Shift+H hides a tab.
            let m = i.modifiers;
            m.mac_cmd && !m.shift && !m.alt && !m.ctrl && i.consume_key(Modifiers::MAC_CMD, k)
        })
    };
    if fire(Key::Q) {
        // Like the close button: asks if connections are open.
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }
    if fire(Key::M) {
        ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
    }
    if fire(Key::H) {
        if let Some(mtm) = objc2::MainThreadMarker::new() {
            objc2_app_kit::NSApplication::sharedApplication(mtm).hide(None);
        }
    }
}
