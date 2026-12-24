//! Live connections of the app: starting, polling and cleaning up the
//! terminal of each tab. Kept apart from `app.rs` so the UI shell stays
//! readable; everything here runs on the UI thread and only hands work to
//! the network runtime.

use crate::app::RustermXApp;
use crate::core::event::Level;
use crate::core::session::{Protocol, SessionConfig};
use crate::core::workspace::TabKind;
use crate::ssh::client::{self, SshParams};
use crate::terminal::emulator::{Feeder, RESET_MODES};
use crate::terminal::local;
use crate::terminal::session::{ConnState, TerminalSession};
use crate::ui::file_manager::FileManager;
use crate::ui::tokens::Status;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};
use uuid::Uuid;

/// Longest jump-host chain followed.
const MAX_HOPS: usize = 8;

/// Can a session of this protocol be connected in this build?
pub fn can_connect(p: Protocol) -> bool {
    matches!(
        p,
        Protocol::Ssh
            | Protocol::Sftp
            | Protocol::LocalShell
            | Protocol::Ftp
            | Protocol::FtpsExplicit
            | Protocol::FtpsImplicit
    )
}

impl RustermXApp {
    fn new_terminal(&self) -> TerminalSession {
        let scrollback = self.settings.terminal.scrollback_lines as usize;
        let s = TerminalSession::new(Some(self.egui_ctx.clone()), scrollback);
        self.settings.terminal.apply_options(&s.term);
        s
    }

    /// Connection status of a tab, as the chrome shows it.
    pub fn tab_status(&self, tab_id: u64) -> Status {
        match self.terminals.get(&tab_id).map(|t| &t.state) {
            Some(ConnState::Connecting(_)) => Status::Connecting,
            Some(ConnState::Connected) => Status::Connected,
            Some(ConnState::Closed { error: Some(_) }) => Status::Error,
            Some(ConnState::Closed { error: None }) | None => Status::Idle,
        }
    }

    /// Status of each saved session that has a tab with a terminal; the
    /// liveliest tab wins. Sessions without one are absent (no dot).
    pub fn session_statuses(&self) -> HashMap<Uuid, Status> {
        let rank = |s: Status| match s {
            Status::Idle => 0,
            Status::Error => 1,
            Status::Connecting => 2,
            Status::Connected => 3,
        };
        let mut out: HashMap<Uuid, Status> = HashMap::new();
        for tab in self.workspace.tabs() {
            let TabKind::Session(id) = tab.kind else {
                continue;
            };
            let st = self.tab_status(tab.id);
            if st == Status::Idle {
                continue;
            }
            let e = out.entry(id).or_insert(st);
            if rank(st) > rank(*e) {
                *e = st;
            }
        }
        out
    }

    /// Number of terminals that are connecting or connected.
    pub fn open_connection_count(&self) -> usize {
        self.terminals
            .values()
            .filter(|t| t.state.is_open())
            .count()
    }

    /// Jump hosts (outermost first) followed by the session itself.
    pub fn resolve_chain(&self, id: Uuid) -> Result<Vec<SessionConfig>, String> {
        let mut chain = Vec::new();
        let mut seen = HashSet::new();
        let mut current = Some(id);
        while let Some(cur) = current {
            if !seen.insert(cur) {
                return Err("the jump-host settings form a loop".into());
            }
            let s = self
                .sessions
                .get(cur)
                .ok_or("a jump host of this session no longer exists")?;
            if cur != id && !s.protocol.is_ssh_based() {
                return Err(format!("jump host “{}” is not an SSH session", s.name));
            }
            chain.push(s.clone());
            if chain.len() > MAX_HOPS {
                return Err(format!("more than {MAX_HOPS} jump hosts"));
            }
            current = s.jump_host;
        }
        chain.reverse();
        Ok(chain)
    }

    /// Opens a new tab with a local shell.
    fn within_session_limit(&mut self, tab_id: u64) -> bool {
        let max = self.settings.performance.max_active_sessions as usize;
        let open = self
            .terminals
            .iter()
            .filter(|(id, t)| **id != tab_id && t.state.is_open())
            .count();
        if max > 0 && open >= max {
            self.toasts.push(
                Level::Warning,
                format!("{max} connections are already open (limit set in Settings › Performance)"),
            );
            return false;
        }
        true
    }

    /// Connects the terminal of `tab_id`, or reconnects it (keeping the
    /// scrollback of an SSH terminal). If the session's saved passwords are
    /// in the locked vault, the unlock dialog comes first.
    pub fn connect_tab(&mut self, tab_id: u64) {
        let session = self
            .workspace
            .tabs()
            .iter()
            .find(|t| t.id == tab_id)
            .and_then(|t| match t.kind {
                TabKind::Session(id) => Some(id),
                _ => None,
            });
        if session.is_some_and(|id| self.needs_vault_unlock(id)) {
            self.request_unlock_for(tab_id);
            return;
        }
        self.connect_tab_unchecked(tab_id);
    }

    /// [`connect_tab`](Self::connect_tab) without the vault check.
    pub fn connect_tab_unchecked(&mut self, tab_id: u64) {
        let Some(tab) = self
            .workspace
            .tabs()
            .iter()
            .find(|t| t.id == tab_id)
            .cloned()
        else {
            return;
        };
        if !self.within_session_limit(tab_id) {
            return;
        }
        if let Some(t) = self.terminals.get_mut(&tab_id) {
            t.stop_retrying();
        }
        match tab.kind {
            TabKind::LocalShell => self.start_local(tab_id),
            TabKind::Session(id) => {
                let Some(cfg) = self.sessions.get(id).cloned() else {
                    return;
                };
                match cfg.protocol {
                    Protocol::Ssh => self.start_ssh(tab_id, id, true),
                    Protocol::LocalShell => self.start_local(tab_id),
                    Protocol::Sftp => self.start_ssh(tab_id, id, false),
                    Protocol::Ftp | Protocol::FtpsExplicit | Protocol::FtpsImplicit => {
                        self.start_ftp(tab_id, cfg)
                    }
                }
            }
            _ => {}
        }
    }

    fn start_local(&mut self, tab_id: u64) {
        // A restarted shell gets a fresh terminal: the old PTY may still
        // report its exit through the old terminal's listener.
        let mut sess = self.new_terminal();
        let _ = sess.begin_connection();
        if let Err(e) = local::start(&mut sess) {
            tracing::warn!("local shell failed to start: {e:#}");
            sess.state = ConnState::Closed {
                error: Some(format!("could not start the local shell: {e:#}")),
            };
        }
        self.terminals.insert(tab_id, sess);
    }

    /// Credential store new connections may use (per Settings › Security).
    fn secret_store(&self) -> Option<std::sync::Arc<dyn crate::security::SecretBackend>> {
        self.credentials.backend(self.settings.security.credentials)
    }

    /// Remote start folder of a session's file manager.
    fn remote_start_dir(&self, id: Uuid) -> String {
        self.sessions
            .get(id)
            .map(|s| s.remote_directory.trim().to_string())
            .filter(|d| !d.is_empty())
            .or_else(|| {
                let d = self.settings.sftp.default_remote_dir.trim();
                (!d.is_empty()).then(|| d.to_string())
            })
            .unwrap_or_else(|| ".".into())
    }

    /// FTP / FTPS: a file-manager-only tab whose connection task logs in
    /// and hands the file manager an FTP client.
    fn start_ftp(&mut self, tab_id: u64, cfg: SessionConfig) {
        let store = self.secret_store();
        if !self.file_managers.contains_key(&tab_id) {
            let fm = FileManager::new(
                &self.settings.sftp,
                self.remote_start_dir(cfg.id),
                true,
                self.egui_ctx.clone(),
            );
            self.file_managers.insert(tab_id, fm);
        }
        if !self.terminals.contains_key(&tab_id) {
            let s = self.new_terminal();
            self.terminals.insert(tab_id, s);
        }
        let sess = self
            .terminals
            .get_mut(&tab_id)
            .expect("terminal present (inserted above)");
        if let Ok(mut c) = sess.secrets.lock() {
            c.store = store;
        }
        let events = sess.begin_connection();
        let params = crate::ftp::session::FtpParams {
            session: cfg.clone(),
            secrets: sess.secrets.clone(),
            extra_roots: Vec::new(),
        };
        let tx = crate::ftp::session::spawn(crate::ssh::runtime().handle(), params, events);
        sess.attach_task(tx);
        sess.sftp_pending = true;
        sess.sftp_error = None;
        self.sessions.mark_connected(cfg.id);
        self.state.push_recent(cfg.id);
        self.mark_state_dirty();
    }

    /// `shell`: open an interactive shell (SSH) or only SFTP (SFTP sessions).
    fn start_ssh(&mut self, tab_id: u64, id: Uuid, shell: bool) {
        if !self.file_managers.contains_key(&tab_id) {
            let remote_start = self.remote_start_dir(id);
            let fm = FileManager::new(
                &self.settings.sftp,
                remote_start,
                !shell || self.settings.sftp.open_with_ssh,
                self.egui_ctx.clone(),
            );
            self.file_managers.insert(tab_id, fm);
        }
        let open_sftp = !shell || self.settings.sftp.open_with_ssh || self.sftp_visible(tab_id);
        let chain = match self.resolve_chain(id) {
            Ok(c) => c,
            Err(e) => {
                self.toasts
                    .push(Level::Error, format!("Cannot connect: {e}"));
                if let Some(t) = self
                    .terminals
                    .get_mut(&tab_id)
                    .filter(|t| t.retry.is_some())
                {
                    t.disconnect();
                }
                return;
            }
        };
        let params_base = (self.known_hosts.clone(), self.settings.ssh.host_key_policy);
        let store = self.secret_store();
        let fresh = !self.terminals.contains_key(&tab_id);
        let sess = if fresh {
            let s = self.new_terminal();
            self.terminals.entry(tab_id).or_insert(s)
        } else {
            self.terminals
                .get_mut(&tab_id)
                .expect("terminal present (checked above)")
        };
        // An attempt made by RustermX itself.
        let attempt = sess.retry.as_ref().map(|r| r.attempt);
        if !fresh && attempt.unwrap_or(1) == 1 {
            let mut feeder = Feeder::default();
            feeder.feed(&sess.term, RESET_MODES);
            feeder.feed(&sess.term, b"\r\n\x1b[2m--- reconnecting ---\x1b[0m\r\n");
        }
        if let Ok(mut c) = sess.secrets.lock() {
            c.store = store;
        }
        let events = sess.begin_connection();
        let resume = chain
            .last()
            .and_then(|c| c.resume_shell)
            .unwrap_or(self.settings.ssh.resume_shell)
            .then(|| sess.shell_name.clone());
        // The new connection starts these itself.
        sess.set_forwards(chain.last().map_or(&[], |c| c.forwards.as_slice()));
        let params = SshParams {
            chain,
            known_hosts: params_base.0,
            policy: params_base.1,
            size: sess.size,
            secrets: sess.secrets.clone(),
            shell,
            open_sftp,
            resume,
            log: sess.log.clone(),
        };
        let tx = client::spawn(
            crate::ssh::runtime().handle(),
            params,
            sess.term.clone(),
            events,
        );
        sess.attach_ssh(tx);
        sess.sftp_pending = open_sftp;
        if attempt.is_some() {
            return;
        }
        sess.focus_requested = true;
        self.sessions.mark_connected(id);
        self.state.push_recent(id);
        self.mark_state_dirty();
    }

    /// Starts the attempts that are due. While RustermX is locked, or a saved
    /// password is in the locked vault, they wait: the first one is made
    /// right after unlocking.
    fn retry_connections(&mut self) {
        let now = Instant::now();
        let waiting: Vec<(u64, Instant)> = self
            .terminals
            .iter()
            .filter_map(|(id, t)| Some((*id, t.retry.as_ref()?.due?)))
            .collect();
        for (tab_id, due) in waiting {
            let session = self
                .workspace
                .tabs()
                .iter()
                .find(|t| t.id == tab_id)
                .and_then(|t| match t.kind {
                    TabKind::Session(id) => self.sessions.get(id),
                    _ => None,
                })
                .map(|s| (s.id, s.protocol == Protocol::Ssh));
            let paused =
                self.view.lock.locked || session.is_some_and(|(id, _)| self.needs_vault_unlock(id));
            let Some(t) = self.terminals.get_mut(&tab_id) else {
                continue;
            };
            let Some((id, shell)) = session else {
                // The saved session was deleted.
                t.disconnect();
                continue;
            };
            if paused {
                t.state = ConnState::Connecting("Reconnecting after unlock".into());
            } else if now < due {
                let left = due - now;
                let secs = left.as_secs() + 1;
                t.state = ConnState::Connecting(format!("Reconnecting in {secs} s"));
                self.egui_ctx
                    .request_repaint_after(left.min(Duration::from_millis(250)));
            } else {
                if let Some(r) = &mut t.retry {
                    r.due = None;
                }
                self.start_ssh(tab_id, id, shell);
            }
        }
    }

    /// A saved session changed: its open connections take over the port
    /// forwardings at once.
    pub(crate) fn update_forwards(&mut self, id: Uuid) {
        let Some(s) = self.sessions.get(id).filter(|s| s.protocol.is_ssh_based()) else {
            return;
        };
        for tab in self.workspace.tabs() {
            if tab.kind == TabKind::Session(id) {
                if let Some(t) = self
                    .terminals
                    .get_mut(&tab.id)
                    .filter(|t| t.state.is_open() && t.retry.is_none())
                {
                    t.set_forwards(&s.forwards);
                }
            }
        }
    }

    pub fn disconnect_tab(&mut self, tab_id: u64) {
        if let Some(t) = self.terminals.get_mut(&tab_id) {
            t.disconnect();
        }
    }

    /// Removes the known_hosts entry that caused a mismatch, then reconnects
    /// so the user is shown the new key and decides again.
    pub fn forget_host_key_and_reconnect(&mut self, tab_id: u64) {
        let Some(m) = self.terminals.get(&tab_id).and_then(|t| t.mismatch.clone()) else {
            return;
        };
        if !m.in_own_file {
            return;
        }
        match self.known_hosts.forget(&m.host, m.port) {
            Ok(n) => {
                tracing::info!(
                    "removed {n} known_hosts entr(y/ies) for {}:{}",
                    m.host,
                    m.port
                );
                self.connect_tab(tab_id);
            }
            Err(e) => self
                .toasts
                .push(Level::Error, format!("Could not update known_hosts: {e:#}")),
        }
    }

    /// Drains connection and terminal events. Runs every frame.
    pub fn poll_terminals(&mut self) {
        self.retry_connections();
        let auto = self.settings.ssh.auto_reconnect;
        let active = self.workspace.active().map(|t| t.id);
        let in_view = self.tabs_in_view();
        let long = Duration::from_secs(self.settings.terminal.notify_after_secs.into());
        let mut finished = Vec::new();
        let mut notices = Vec::new();
        let mut credentials = Vec::new();
        for (tab_id, sess) in self.terminals.iter_mut() {
            let out = sess.poll();
            credentials.extend(out.credentials);
            if in_view.contains(tab_id) {
                sess.unseen_result = false;
            } else if let Some(d) = out.finished.filter(|d| *d >= long) {
                if self.settings.terminal.notify_finished {
                    sess.unseen_result = true;
                    finished.push((*tab_id, d));
                }
            }
            for (port, why) in out.forward_errors {
                notices.push(format!("Port forwarding {port} did not start: {why}"));
            }
            // A program may set the clipboard, but only one the user is looking
            // at: not a forgotten tab, just before something else is pasted.
            if in_view.contains(tab_id) {
                for text in out.clipboard {
                    self.clipboard.write(text);
                }
            }
            if let Some(banner) = sess.banner.take() {
                let mut text = banner.replace("\r\n", "\n").replace('\n', "\r\n");
                text.push_str("\r\n");
                Feeder::default().feed(&sess.term, text.as_bytes());
            }
            if let (Some(before), ConnState::Closed { error: Some(e) }) =
                (out.interrupted, sess.state.clone())
            {
                if auto {
                    if before == 0 && Some(*tab_id) != active {
                        notices.push(format!("A background session is reconnecting: {e}"));
                    }
                    sess.schedule_retry(before, e);
                    self.egui_ctx.request_repaint();
                } else {
                    sess.stop_retrying();
                }
            }
            if out.state_changed && Some(*tab_id) != active {
                if let ConnState::Closed { error: Some(e) } = &sess.state {
                    notices.push(format!("A background session closed: {e}"));
                }
            }
        }
        for n in notices {
            self.toasts.push(Level::Warning, n);
        }
        for (id, d) in finished {
            self.command_finished(id, d);
        }
        if !credentials.is_empty() {
            self.apply_credential_updates(credentials);
        }
    }

    /// Terminals the user can see right now: none while RustermX is locked or
    /// another window is in use.
    fn tabs_in_view(&self) -> Vec<u64> {
        let focused = self.egui_ctx.input(|i| {
            i.viewport().focused.unwrap_or(true) && i.viewport().visible() != Some(false)
        });
        if !focused || self.view.lock.locked {
            return Vec::new();
        }
        let split = self.workspace.split().filter(|s| !s.maximized);
        self.workspace
            .active_id()
            .into_iter()
            .chain(split.map(|s| s.other))
            .collect()
    }

    /// A long command ended in a terminal that is not in view. The command
    /// itself is not named: it may contain secrets, and notifications show
    /// on locked screens.
    fn command_finished(&mut self, tab_id: u64, took: Duration) {
        let took = crate::terminal::finished::duration_text(took);
        let label = self
            .workspace
            .tabs()
            .iter()
            .find(|t| t.id == tab_id)
            .map(|t| self.tab_label(t))
            .unwrap_or_default();
        if !self
            .egui_ctx
            .input(|i| i.viewport().focused.unwrap_or(true))
        {
            let body = if self.view.lock.locked {
                format!("It ran for {took}.")
            } else {
                format!("{label}: it ran for {took}.")
            };
            crate::utils::notify::show(self.view.window, "Command finished".into(), body);
            self.egui_ctx
                .send_viewport_cmd(eframe::egui::ViewportCommand::RequestUserAttention(
                    eframe::egui::UserAttentionType::Informational,
                ));
        }
        self.toasts.push_with(
            Level::Success,
            format!("“{label}”: a command finished after {took}"),
            None,
            vec![crate::ui::toasts::ToastAction::ShowTab(tab_id)],
        );
    }

    /// Drops terminals whose tab was closed (closing their connections).
    pub fn prune_terminals(&mut self) {
        let alive: HashSet<u64> = self.workspace.tabs().iter().map(|t| t.id).collect();
        for (id, t) in &self.terminals {
            if !alive.contains(id) {
                t.stop_log();
            }
        }
        self.terminals.retain(|id, _| alive.contains(id));
        let gone: Vec<u64> = self
            .file_managers
            .keys()
            .filter(|id| !alive.contains(id))
            .copied()
            .collect();
        for id in gone {
            self.file_managers.remove(&id);
            self.transfers.cancel_tab(id);
            self.stop_edits(self.edits.of_tab(id));
        }
    }

    /// Applies the scrollback and word-separator settings to every open
    /// terminal (old lines beyond a smaller limit are dropped).
    pub fn apply_term_options(&mut self) {
        for t in self.terminals.values() {
            self.settings.terminal.apply_options(&t.term);
        }
    }

    /// Is the file manager of this tab shown?
    pub fn sftp_visible(&self, tab_id: u64) -> bool {
        self.file_managers.get(&tab_id).is_some_and(|f| f.visible)
    }

    /// Shows or hides the file manager of an SSH tab, opening SFTP if needed.
    pub fn toggle_file_manager(&mut self, tab_id: u64) {
        let Some(fm) = self.file_managers.get_mut(&tab_id) else {
            return;
        };
        fm.visible = !fm.visible;
        if fm.visible {
            if let Some(t) = self.terminals.get_mut(&tab_id) {
                if t.state.is_open() {
                    t.request_sftp();
                }
            }
        }
    }

    /// Shows a path from the terminal in the tab's file panel.
    pub fn show_in_file_panel(&mut self, tab_id: u64, path: &str) {
        if !self.sftp_visible(tab_id) {
            self.toggle_file_manager(tab_id);
        }
        if let Some(fm) = self.file_managers.get_mut(&tab_id) {
            fm.open_remote(path);
        }
    }

    /// Files dropped from the operating system anywhere on the window are
    /// uploaded through the active tab's file panel, which opens if needed.
    /// (The windowing library gives no pointer position during an OS drag,
    /// so the target is the remote folder the panel shows.)
    pub fn route_dropped_files(&mut self, ctx: &eframe::egui::Context) {
        let dropped: Vec<std::path::PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .filter(|p| !p.as_os_str().is_empty())
                .collect()
        });
        if dropped.is_empty() {
            return;
        }
        let tab = self.workspace.active_id();
        let Some(fm) = tab.and_then(|id| self.file_managers.get_mut(&id)) else {
            self.toasts.push(
                Level::Info,
                "To upload files, drop them on an SSH, SFTP or FTP session tab.",
            );
            return;
        };
        fm.drop_files(dropped);
        if let Some(t) = tab.and_then(|id| self.terminals.get_mut(&id)) {
            if t.state.is_open() && t.sftp.is_none() && !t.sftp_pending {
                t.request_sftp();
            }
        }
    }

    /// While files are dragged over the window: where they will go, for a
    /// tab whose file panel is closed (the open panel shows its own).
    pub fn file_drop_hint(&self, ctx: &eframe::egui::Context) {
        if ctx.input(|i| i.raw.hovered_files.is_empty()) {
            return;
        }
        let fm = self
            .workspace
            .active_id()
            .and_then(|id| self.file_managers.get(&id));
        if fm.is_some_and(|f| f.visible) {
            return;
        }
        let text = match fm {
            Some(f) if !f.remote_path().is_empty() => {
                format!("Drop to upload to {}", f.remote_path())
            }
            Some(_) => "Drop to upload to the server".to_string(),
            None => "Files can be uploaded to SSH, SFTP and FTP sessions".to_string(),
        };
        let t = self.chrome;
        let rect = ctx.content_rect().shrink(12.0);
        let p = ctx.layer_painter(eframe::egui::LayerId::new(
            eframe::egui::Order::Foreground,
            eframe::egui::Id::unique("file_drop_hint"),
        ));
        p.rect_filled(rect, 8.0, t.bg_app.gamma_multiply(0.85));
        p.rect_stroke(
            rect,
            8.0,
            eframe::egui::Stroke::new(1.5, if fm.is_some() { t.accent } else { t.text_muted }),
            eframe::egui::StrokeKind::Inside,
        );
        p.text(
            rect.center(),
            eframe::egui::Align2::CENTER_CENTER,
            text,
            eframe::egui::FontId::proportional(18.0),
            t.text_primary,
        );
    }

    /// Collects finished transfers and starts queued ones. Runs every frame.
    pub fn poll_transfers(&mut self) {
        for f in self.transfers.poll() {
            let sftp = self.terminals.get(&f.tab_id).and_then(|t| t.sftp.clone());
            if let Some(fm) = self.file_managers.get_mut(&f.tab_id) {
                fm.transfer_finished(f.direction, &sftp);
            }
            if !f.ok && !f.cancelled {
                self.toasts.push(Level::Error, f.message);
            } else if f.ok && f.direction == crate::sftp::transfer::Direction::Download {
                use crate::ui::toasts::ToastAction;
                let name = f
                    .local
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.toasts.push_with(
                    Level::Success,
                    format!("“{name}” saved to"),
                    Some(f.local.display().to_string()),
                    vec![
                        ToastAction::ShowInFolder(f.local.clone()),
                        ToastAction::Open(f.local.clone()),
                    ],
                );
            }
        }
        let tabs = self.transfers.waiting_tabs();
        if tabs.is_empty() {
            return;
        }
        for tab in tabs {
            // After a reconnect with the file panel closed.
            if let Some(t) = self.terminals.get_mut(&tab) {
                if t.state == ConnState::Connected && t.sftp_error.is_none() {
                    t.request_sftp();
                }
            }
        }
        let limit = self.settings.sftp.max_concurrent_transfers as usize;
        let terminals = &self.terminals;
        self.transfers
            .pump(limit, crate::ssh::runtime().handle(), |tab| {
                Self::file_access(terminals, tab)
            });
    }
}

// ----- terminal tools (find, clear, save output, session log) ----------------------

impl RustermXApp {
    /// Name used in suggested file names and the log header.
    fn terminal_label(&self, tab_id: u64) -> (String, String) {
        let kind = self
            .workspace
            .tabs()
            .iter()
            .find(|t| t.id == tab_id)
            .map(|t| t.kind.clone());
        match kind.and_then(|k| match k {
            TabKind::Session(id) => self.sessions.get(id),
            _ => None,
        }) {
            Some(s) => (s.name.clone(), format!("{} ({})", s.name, s.endpoint())),
            None => ("local-shell".into(), "Local shell".into()),
        }
    }

    fn suggested_file(&self, tab_id: u64, ext: &str) -> (Option<std::path::PathBuf>, String) {
        let (name, _) = self.terminal_label(tab_id);
        let safe: String = name
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        let stamp = crate::utils::time::file_stamp();
        (
            self.settings.general.default_download_dir.clone(),
            format!("{safe}-{stamp}.{ext}"),
        )
    }

    /// Opens (or focuses) the find bar of a terminal tab.
    pub fn open_find(&mut self, tab_id: u64) {
        if let Some(t) = self.terminals.get_mut(&tab_id) {
            t.search.get_or_insert_with(Default::default).focus = true;
        }
    }

    /// Clears screen and scrollback. Inside a full-screen program (vim,
    /// htop…) the screen belongs to the program, so only the scrollback goes.
    pub fn clear_terminal(&mut self, tab_id: u64) {
        let Some(t) = self.terminals.get_mut(&tab_id) else {
            return;
        };
        let alt = {
            let mut term = t.term.lock();
            let alt = term
                .mode()
                .contains(alacritty_terminal::term::TermMode::ALT_SCREEN);
            if alt {
                crate::terminal::search::clear_scrollback(&mut term);
            } else {
                crate::terminal::search::clear_all(&mut term);
            }
            alt
        };
        t.line_clock.clear();
        if let Some(s) = t.search.as_mut() {
            s.current = None;
        }
        // Ask the shell to redraw its prompt at the top.
        if !alt && t.state.is_open() {
            t.write(&b"\x0c"[..]);
        }
        t.focus_requested = true;
    }

    pub fn clear_scrollback(&mut self, tab_id: u64) {
        if let Some(t) = self.terminals.get_mut(&tab_id) {
            crate::terminal::search::clear_scrollback(&mut t.term.lock());
            // Line numbers restart, so the recorded arrival times no longer match.
            t.line_clock.clear();
            if let Some(s) = t.search.as_mut() {
                s.current = None;
            }
        }
    }

    /// Saves scrollback and screen as a text file.
    pub fn save_terminal_output(&mut self, tab_id: u64) {
        let Some(t) = self.terminals.get(&tab_id) else {
            return;
        };
        let text = crate::terminal::search::buffer_text(&t.term);
        let (dir, file) = self.suggested_file(tab_id, "txt");
        self.pick_path(
            move |d| {
                let d = d
                    .set_title("Save terminal output")
                    .add_filter("Text", &["txt", "log"])
                    .set_file_name(file);
                match dir {
                    Some(dir) => d.set_directory(dir),
                    None => d,
                }
                .save_file()
            },
            move |app, path| {
                let shown = path.display().to_string();
                app.in_background(
                    move || std::fs::write(&path, text).map_err(|e| e.to_string()),
                    move |app, r| match r {
                        Some(Ok(())) => app.notify(Level::Success, format!("Saved {shown}")),
                        Some(Err(e)) => app.notify(Level::Error, format!("Could not save: {e}")),
                        None => app.notify(Level::Error, "Could not save."),
                    },
                );
            },
        );
    }

    /// Starts or stops writing the session's output to a log file.
    pub fn toggle_session_log(&mut self, tab_id: u64) {
        let Some(t) = self.terminals.get(&tab_id) else {
            return;
        };
        if t.logging() {
            let path = t
                .log
                .lock()
                .ok()
                .and_then(|l| l.as_ref().map(|f| f.path().to_path_buf()));
            t.stop_log();
            if let Some(p) = path {
                self.notify(Level::Info, format!("Session log saved to {}", p.display()));
            }
            return;
        }
        if !t.can_log() {
            self.notify(
                Level::Warning,
                "Session logging is available for SSH sessions; use \"Save output\" for local shells.",
            );
            return;
        }
        let (dir, file) = self.suggested_file(tab_id, "log");
        let (_, title) = self.terminal_label(tab_id);
        self.pick_path(
            move |d| {
                let d = d
                    .set_title("Log session output to…")
                    .add_filter("Log", &["log", "txt"])
                    .set_file_name(file);
                match dir {
                    Some(dir) => d.set_directory(dir),
                    None => d,
                }
                .save_file()
            },
            move |app, path| app.start_session_log(tab_id, &title, &path),
        );
    }

    fn start_session_log(&mut self, tab_id: u64, title: &str, path: &std::path::Path) {
        match crate::terminal::logging::LogFile::open(path, title) {
            Ok(f) => {
                if let Some(t) = self.terminals.get(&tab_id) {
                    if let Ok(mut l) = t.log.lock() {
                        *l = Some(f);
                    }
                }
                self.notify(Level::Success, format!("Logging to {}", path.display()));
            }
            Err(e) => self.notify(Level::Error, format!("Could not start the log: {e}")),
        }
    }
}
