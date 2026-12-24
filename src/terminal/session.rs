//! One live terminal: the emulator, its connection backend, and the
//! messages flowing between the connection and the UI.
//!
//! Each tab with a terminal owns one [`TerminalSession`]. Dropping it closes
//! the connection (SSH task or local shell) and frees its resources.

use super::emulator::{new_term, GridSize, Listener, SharedTerm, TermEvent, Writer};
use super::finished::{CommandWatch, Watch};
use super::paste::{Paste, Progress};
use super::reconnect::{self, Retry};
use crate::core::forward::PortForward;
use crate::ssh::forward::ForwardState;
use alacritty_terminal::event_loop::{EventLoopSender, Msg};
use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc::UnboundedSender, oneshot};
use zeroize::Zeroizing;

#[derive(Debug, Clone, PartialEq)]
pub enum ConnState {
    /// Connecting; the text says which step (for the status line).
    Connecting(String),
    Connected,
    /// Closed normally (`error: None`) or after a failure.
    Closed {
        error: Option<String>,
    },
}

impl ConnState {
    pub fn is_open(&self) -> bool {
        !matches!(self, ConnState::Closed { .. })
    }
}

/// Something the connection needs the user to decide or type.
#[derive(Debug, Clone, PartialEq)]
pub enum PromptKind {
    /// First connection to a host: trust its key?
    HostKey {
        host: String,
        port: u16,
        algorithm: String,
        fingerprint: String,
        /// The host is known by a key of another kind.
        other_known: bool,
    },
    /// A single secret: password, key passphrase or proxy password.
    Secret {
        title: String,
        message: String,
        retry: bool,
        /// Offer a "Remember" checkbox (`Some(ticked by default)`), shown
        /// only when a credential store can take the secret.
        remember: Option<bool>,
    },
    /// Server-driven keyboard-interactive questions (`echo` per prompt).
    KeyboardInteractive {
        title: String,
        instructions: String,
        prompts: Vec<(String, bool)>,
    },
}

pub enum PromptAnswer {
    /// Trust the host key and record it in known_hosts.
    TrustAndSave,
    /// Trust the host key for this connection only.
    TrustOnce,
    Values(Vec<Zeroizing<String>>),
    /// Answer to a `Secret` prompt that offered "Remember".
    Secret {
        value: Zeroizing<String>,
        remember: bool,
    },
    Cancel,
}

/// A prompt waiting for the user. Dropping it unanswered cancels.
pub struct PendingPrompt {
    pub kind: PromptKind,
    reply: Option<oneshot::Sender<PromptAnswer>>,
}

impl PendingPrompt {
    pub fn new(kind: PromptKind) -> (Self, oneshot::Receiver<PromptAnswer>) {
        let (tx, rx) = oneshot::channel();
        (
            Self {
                kind,
                reply: Some(tx),
            },
            rx,
        )
    }

    pub fn answer(mut self, a: PromptAnswer) {
        if let Some(tx) = self.reply.take() {
            let _ = tx.send(a);
        }
    }
}

/// A recorded host key no longer matches: the connection was refused.
#[derive(Debug, Clone, PartialEq)]
pub struct HostKeyMismatch {
    pub host: String,
    pub port: u16,
    pub algorithm: String,
    pub fingerprint: String,
    pub file: PathBuf,
    pub line: usize,
    /// `true` if the stale entry is in RustermX's own file (so it can offer
    /// to remove it); `false` for `~/.ssh/known_hosts`, which it never edits.
    pub in_own_file: bool,
}

/// An SFTP client on the connection's transport (shared by the file manager
/// and the transfer queue).
pub type Sftp = Arc<russh_sftp::client::SftpSession>;

pub enum ConnEvent {
    State(ConnState),
    /// The connection failed because of the network (sent before the state).
    Interrupted,
    /// Remote file access opened (SFTP subsystem or FTP login), or failed.
    Sftp(Result<crate::sftp::Remote, String>),
    Prompt(PendingPrompt),
    /// Pre-authentication banner from the server.
    Banner(String),
    HostKeyMismatch(HostKeyMismatch),
    /// A port forwarding started or could not.
    Forward(PortForward, ForwardState),
    /// A secret was saved to or removed from the credential store.
    Credential(crate::security::CredentialUpdate),
}

pub enum ConnCommand {
    Input(Cow<'static, [u8]>),
    /// Pasted text, sent piece by piece as the server takes it.
    Paste(Paste),
    Resize(GridSize),
    /// Open an SFTP channel on the existing transport.
    OpenSftp,
    /// The port forwardings that should run from now on.
    Forwards(Vec<PortForward>),
    Close,
}

/// Secrets typed during this connection, kept in memory only so a reconnect
/// in the same tab does not ask again. Wiped when the tab closes.
/// Also carries the credential store handle for saved secrets.
#[derive(Default)]
pub struct SecretCache {
    map: HashMap<String, Zeroizing<String>>,
    /// Credential store the connection may read saved secrets from and save
    /// new ones to (set by the UI before connecting; `None` = never save).
    pub store: Option<std::sync::Arc<dyn crate::security::SecretBackend>>,
}

impl SecretCache {
    pub fn get(&self, key: &str) -> Option<Zeroizing<String>> {
        self.map.get(key).cloned()
    }
    pub fn put(&mut self, key: String, value: Zeroizing<String>) {
        self.map.insert(key, value);
    }
    pub fn forget(&mut self, key: &str) {
        self.map.remove(key);
    }
    /// Wipes every secret typed during this connection (the lock screen).
    pub fn clear(&mut self) {
        self.map.clear();
    }
}

pub type Secrets = Arc<Mutex<SecretCache>>;

/// Sending side handed to a connection task.
#[derive(Clone)]
pub struct ConnSender {
    tx: Sender<(u64, ConnEvent)>,
    generation: u64,
    repaint: Option<eframe::egui::Context>,
}

impl ConnSender {
    pub fn send(&self, ev: ConnEvent) {
        let _ = self.tx.send((self.generation, ev));
        if let Some(ctx) = &self.repaint {
            ctx.request_repaint();
        }
    }
    pub fn state(&self, s: ConnState) {
        self.send(ConnEvent::State(s));
    }
    pub fn repaint(&self) {
        if let Some(ctx) = &self.repaint {
            ctx.request_repaint();
        }
    }
}

enum Backend {
    None,
    Ssh(UnboundedSender<ConnCommand>),
    Local(EventLoopSender),
}

/// What changed during [`TerminalSession::poll`] that the app may want to
/// surface (toasts, tab titles, clipboard).
#[derive(Debug, Default)]
pub struct PollOutcome {
    /// The network dropped the connection; the attempts before this one.
    pub interrupted: Option<u32>,
    pub state_changed: bool,
    pub clipboard: Vec<String>,
    pub bell: bool,
    pub credentials: Vec<crate::security::CredentialUpdate>,
    /// Port forwardings that could not start: port and reason.
    pub forward_errors: Vec<(String, String)>,
    /// A command ended after running this long.
    pub finished: Option<Duration>,
}

pub struct TerminalSession {
    pub term: SharedTerm,
    pub listener: Listener,
    term_rx: Receiver<TermEvent>,
    conn_tx: Sender<(u64, ConnEvent)>,
    conn_rx: Receiver<(u64, ConnEvent)>,
    /// Incremented per connection attempt; events of older attempts are
    /// ignored so a late "closed" cannot clobber a reconnect.
    generation: u64,
    repaint: Option<eframe::egui::Context>,
    backend: Backend,
    pub state: ConnState,
    pub title: Option<String>,
    pub size: GridSize,
    /// A size asked for, waiting to settle.
    wanted_size: Option<(GridSize, Instant)>,
    /// The widget has set a size once.
    sized: bool,
    pub prompts: VecDeque<PendingPrompt>,
    pub mismatch: Option<HostKeyMismatch>,
    pub banner: Option<String>,
    pub connected_at: Option<Instant>,
    /// Connecting again by itself: the attempt waiting or running.
    pub retry: Option<Retry>,
    /// Attempts the current connection took.
    attempts: u32,
    interrupted: bool,
    /// Name of this tab's shell on the server, if it is to outlive the
    /// connection. A new one once the user has ended the shell.
    pub shell_name: String,
    pub secrets: Secrets,
    /// Set to give the terminal keyboard focus on its next frame.
    pub focus_requested: bool,
    /// Remote file access (SFTP on this SSH connection, or the FTP client),
    /// once opened.
    pub sftp: Option<crate::sftp::Remote>,
    pub sftp_error: Option<String>,
    /// An SFTP channel was requested and has not answered yet.
    pub sftp_pending: bool,
    /// Port forwardings of this connection.
    pub forwards: Vec<(PortForward, ForwardState)>,
    /// The find bar, while open.
    pub search: Option<super::search::TermSearch>,
    /// Session log (SSH output), while one is being written.
    pub log: super::logging::SessionLog,
    /// The paste being sent: its length and progress.
    pasting: Option<(usize, Arc<Progress>)>,
    /// Input typed while a local shell is being pasted into.
    held_input: Mutex<Vec<u8>>,
    /// The command running since Enter was pressed.
    watch: Mutex<Option<CommandWatch>>,
    /// A long command ended here and the tab was not looked at since.
    pub unseen_result: bool,
    /// Arrival time of each line, for the timestamp gutter.
    pub line_clock: super::line_clock::LineClock,
}

impl TerminalSession {
    /// Output of this tab can be logged (SSH; the local shell's PTY is read
    /// inside alacritty's event loop, out of RustermX's reach).
    pub fn can_log(&self) -> bool {
        !matches!(self.backend, Backend::Local(_))
    }

    /// Is a session log being written?
    pub fn logging(&self) -> bool {
        self.log.lock().is_ok_and(|l| l.is_some())
    }

    /// Stops the session log, if any.
    pub fn stop_log(&self) {
        if let Some(f) = self.log.lock().ok().and_then(|mut l| l.take()) {
            f.finish();
        }
    }

    pub fn new(repaint: Option<eframe::egui::Context>, scrollback: usize) -> Self {
        let (term_tx, term_rx) = channel();
        let (conn_tx, conn_rx) = channel();
        let listener = Listener::new(term_tx, repaint.clone());
        let size = GridSize::DEFAULT;
        Self {
            term: new_term(listener.clone(), size, scrollback),
            listener,
            term_rx,
            conn_tx,
            conn_rx,
            repaint,
            generation: 0,
            backend: Backend::None,
            state: ConnState::Connecting("Starting…".into()),
            title: None,
            size,
            wanted_size: None,
            sized: false,
            prompts: VecDeque::new(),
            mismatch: None,
            banner: None,
            connected_at: None,
            retry: None,
            attempts: 0,
            shell_name: crate::ssh::resume::new_name(),
            interrupted: false,
            secrets: Arc::default(),
            focus_requested: true,
            sftp: None,
            sftp_error: None,
            sftp_pending: false,
            forwards: Vec::new(),
            search: None,
            log: super::logging::new_log(),
            pasting: None,
            held_input: Default::default(),
            watch: Default::default(),
            unseen_result: false,
            line_clock: Default::default(),
        }
    }

    /// Asks the SSH task for an SFTP channel (no-op if one is open or pending).
    pub fn request_sftp(&mut self) {
        if self.sftp.is_some() || self.sftp_pending {
            return;
        }
        if let Backend::Ssh(tx) = &self.backend {
            if tx.send(ConnCommand::OpenSftp).is_ok() {
                self.sftp_pending = true;
                self.sftp_error = None;
            }
        }
    }

    /// Sets the port forwardings that should run. Unchanged ones go on
    /// undisturbed; a connection that is still starting takes the new ones.
    pub fn set_forwards(&mut self, rules: &[PortForward]) {
        let mut old = std::mem::take(&mut self.forwards);
        for f in rules.iter().filter(|f| f.enabled) {
            let state = old
                .iter()
                .position(|(o, _)| o == f)
                .map_or(ForwardState::Starting, |i| old.swap_remove(i).1);
            self.forwards.push((f.clone(), state));
        }
        if let Backend::Ssh(tx) = &self.backend {
            let _ = tx.send(ConnCommand::Forwards(rules.to_vec()));
        }
    }

    /// Starts a new connection attempt: closes any previous backend and
    /// returns the event sender for the new one.
    pub fn begin_connection(&mut self) -> ConnSender {
        self.close_backend();
        self.generation += 1;
        self.mismatch = None;
        self.interrupted = false;
        self.state = ConnState::Connecting("Connecting…".into());
        ConnSender {
            tx: self.conn_tx.clone(),
            generation: self.generation,
            repaint: self.repaint.clone(),
        }
    }

    /// Attaches an SSH task's command channel (replacing any previous one).
    /// Attaches an SSH task's command channel. Call after
    /// [`Self::begin_connection`].
    pub fn attach_ssh(&mut self, tx: UnboundedSender<ConnCommand>) {
        let w = tx.clone();
        let writer: Writer = Arc::new(move |b| {
            let _ = w.send(ConnCommand::Input(b));
        });
        self.listener.set_writer(Some(writer));
        self.backend = Backend::Ssh(tx);
    }

    /// Attaches a connection task that has no terminal (FTP): it only takes
    /// [`ConnCommand::Close`]. Call after [`Self::begin_connection`].
    pub fn attach_task(&mut self, tx: UnboundedSender<ConnCommand>) {
        self.listener.set_writer(None);
        self.backend = Backend::Ssh(tx);
    }

    /// Attaches a local PTY event loop.
    pub fn attach_local(&mut self, tx: EventLoopSender) {
        self.close_backend();
        let w = tx.clone();
        let writer: Writer = Arc::new(move |b| {
            let _ = w.send(Msg::Input(b));
        });
        self.listener.set_writer(Some(writer));
        self.backend = Backend::Local(tx);
        self.state = ConnState::Connected;
        self.connected_at = Some(Instant::now());
    }

    pub fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        if !matches!(self.state, ConnState::Connected) {
            return;
        }
        let bytes = bytes.into();
        if bytes.is_empty() {
            return;
        }
        if let Ok(mut w) = self.watch.lock() {
            if !w.as_ref().is_some_and(CommandWatch::is_running) {
                *w = bytes
                    .ends_with(b"\r")
                    .then(|| CommandWatch::start(&self.term, Instant::now()))
                    .flatten();
            }
        }
        match &self.backend {
            Backend::Ssh(tx) => {
                let _ = tx.send(ConnCommand::Input(bytes));
            }
            // Typed during a paste: wait, so it does not land inside it.
            Backend::Local(_) if self.pasting().is_some() => {
                if let Ok(mut q) = self.held_input.lock() {
                    q.extend_from_slice(&bytes);
                }
            }
            Backend::Local(tx) => {
                let _ = tx.send(Msg::Input(bytes));
            }
            Backend::None => {}
        }
    }

    /// Pastes `text` (line ends `\n`), as a bracketed paste when the program
    /// asked for that. It is sent in the background: see [`Self::pasting`].
    /// Refused while an earlier paste is still being sent.
    pub fn paste(&mut self, text: &str, bracketed: bool) -> bool {
        if !matches!(self.state, ConnState::Connected) || text.is_empty() {
            return true;
        }
        if self.pasting().is_some() {
            return false;
        }
        let (mut paste, progress) = Paste::new(text, bracketed);
        let len = paste.len();
        match &self.backend {
            Backend::Ssh(tx) => {
                let _ = tx.send(ConnCommand::Paste(paste));
            }
            Backend::Local(tx) if len <= super::paste::CHUNK => {
                while let Some(b) = paste.next_chunk() {
                    let _ = tx.send(Msg::Input(b.into()));
                }
            }
            Backend::Local(tx) => {
                // The PTY does not say when it has taken the input, so the
                // pieces are paced (about 1 MB a second).
                let tx = tx.clone();
                let repaint = self.repaint.clone();
                std::thread::spawn(move || {
                    while let Some(b) = paste.next_chunk() {
                        if tx.send(Msg::Input(b.into())).is_err() {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(8));
                    }
                    drop(paste);
                    if let Some(ctx) = repaint {
                        ctx.request_repaint();
                    }
                });
            }
            Backend::None => return true,
        }
        self.pasting = Some((len, progress));
        true
    }

    /// Progress (0 to 1) of the paste being sent, if any.
    pub fn pasting(&self) -> Option<f32> {
        self.pasting
            .as_ref()
            .filter(|(_, p)| !p.over())
            .map(|(len, p)| p.sent() as f32 / (*len).max(1) as f32)
    }

    pub fn cancel_paste(&self) {
        if let Some((_, p)) = &self.pasting {
            p.cancel();
        }
    }

    /// Asks for a new size. While it keeps changing (the window edge is
    /// dragged, a panel slides) nothing happens; it is applied once it has
    /// been the same for a moment, so the program redraws once, not for
    /// every step.
    pub fn request_size(&mut self, size: GridSize) {
        const SETTLE: Duration = Duration::from_millis(50);
        if size == self.size {
            self.wanted_size = None;
            return;
        }
        let now = Instant::now();
        let since = match self.wanted_size {
            Some((s, t)) if s == size => t,
            // The first layout applies at once, as does a pause in between.
            None if !self.sized => now - SETTLE,
            _ => now,
        };
        if now - since >= SETTLE {
            self.sized = true;
            self.wanted_size = None;
            self.resize(size);
        } else {
            self.wanted_size = Some((size, since));
            if let Some(ctx) = &self.repaint {
                ctx.request_repaint_after(SETTLE - (now - since));
            }
        }
    }

    /// Resizes the grid and tells the remote side.
    pub fn resize(&mut self, size: GridSize) {
        if size == self.size {
            return;
        }
        let grid_changed = (size.cols, size.rows) != (self.size.cols, self.size.rows);
        self.size = size;
        self.listener.set_size(size);
        if grid_changed {
            self.term.lock().resize(size);
        }
        match &self.backend {
            Backend::Ssh(tx) => {
                let _ = tx.send(ConnCommand::Resize(size));
            }
            Backend::Local(tx) => {
                let _ = tx.send(Msg::Resize(size.window_size()));
            }
            Backend::None => {}
        }
    }

    fn close_backend(&mut self) {
        match std::mem::replace(&mut self.backend, Backend::None) {
            Backend::Ssh(tx) => {
                if self.state == ConnState::Connected {
                    self.shell_name = crate::ssh::resume::new_name();
                }
                let _ = tx.send(ConnCommand::Close);
            }
            Backend::Local(tx) => {
                let _ = tx.send(Msg::Shutdown);
            }
            Backend::None => {}
        }
        self.listener.set_writer(None);
        // Unanswered prompts of the old connection are cancelled.
        self.prompts.clear();
        self.sftp = None;
        self.sftp_pending = false;
        self.forwards.clear();
    }

    /// Closes the connection; the terminal content stays visible.
    pub fn disconnect(&mut self) {
        self.close_backend();
        self.stop_retrying();
        if self.state.is_open() {
            self.state = ConnState::Closed { error: None };
        }
    }

    /// If the connection that now ends in `closed` should be tried again: the
    /// attempts to count so far. A first connection that fails is not
    /// repeated; the user is there and sees why.
    fn attempts_before(&self, closed: &ConnState) -> Option<u32> {
        if !self.interrupted || *closed == (ConnState::Closed { error: None }) {
            return None;
        }
        if self.state == ConnState::Connected {
            let lasted = self.connected_at.map(|t| t.elapsed()).unwrap_or_default();
            return Some(reconnect::carried_over(self.attempts, lasted));
        }
        self.retry.as_ref().map(|r| r.attempt)
    }

    /// Forgets the attempts so far (the user connects or gives up).
    pub fn stop_retrying(&mut self) {
        self.retry = None;
        self.attempts = 0;
    }

    /// Plans another attempt after the network dropped the connection (or
    /// the last attempt). Shows as connecting, so Disconnect stops it.
    pub fn schedule_retry(&mut self, previous: u32, error: String) {
        self.retry = Some(Retry::after(previous, error, Instant::now()));
        self.state = ConnState::Connecting("Connection lost".into());
    }

    /// Follows the running command; its duration once it has ended.
    fn check_command(&mut self) -> Option<Duration> {
        let slot = self.watch.get_mut().ok()?;
        let watch = slot.as_mut()?;
        if !matches!(self.state, ConnState::Connected) {
            *slot = None;
            return None;
        }
        match watch.check(&self.term, Instant::now()) {
            Watch::Running => None,
            Watch::Settling(left) => {
                if let Some(ctx) = &self.repaint {
                    ctx.request_repaint_after(left);
                }
                None
            }
            Watch::Finished(d) => {
                *slot = None;
                Some(d)
            }
            Watch::Dropped => {
                *slot = None;
                None
            }
        }
    }

    /// Processes pending events. Called once per frame by the UI.
    pub fn poll(&mut self) -> PollOutcome {
        let mut out = PollOutcome {
            finished: self.check_command(),
            ..Default::default()
        };
        if self.pasting.is_some() && self.pasting().is_none() {
            self.pasting = None;
            let held = self
                .held_input
                .lock()
                .map(|mut q| std::mem::take(&mut *q))
                .unwrap_or_default();
            self.write(held);
        }
        while let Ok((generation, ev)) = self.conn_rx.try_recv() {
            if generation != self.generation {
                continue;
            }
            match ev {
                ConnEvent::Interrupted => self.interrupted = true,
                ConnEvent::State(s) => {
                    if s == ConnState::Connected {
                        self.connected_at = Some(Instant::now());
                        self.attempts = self.retry.take().map_or(0, |r| r.attempt);
                    }
                    if !s.is_open() {
                        out.interrupted = self.attempts_before(&s);
                        if out.interrupted.is_none() {
                            self.stop_retrying();
                        }
                        self.prompts.clear();
                        self.sftp = None;
                        self.sftp_pending = false;
                        self.forwards.clear();
                        self.listener.set_writer(None);
                        self.backend = Backend::None;
                    }
                    self.state = s;
                    out.state_changed = true;
                }
                ConnEvent::Sftp(r) => {
                    self.sftp_pending = false;
                    match r {
                        Ok(s) => {
                            self.sftp = Some(s);
                            self.sftp_error = None;
                        }
                        Err(e) => self.sftp_error = Some(e),
                    }
                    out.state_changed = true;
                }
                ConnEvent::Prompt(p) => self.prompts.push_back(p),
                ConnEvent::Forward(f, state) => {
                    if let Some(e) = self.forwards.iter_mut().find(|(o, _)| *o == f) {
                        if let ForwardState::Failed(why) = &state {
                            out.forward_errors.push((f.listen(), why.clone()));
                        }
                        e.1 = state;
                    }
                }
                ConnEvent::Banner(b) => self.banner = Some(b),
                ConnEvent::HostKeyMismatch(m) => self.mismatch = Some(m),
                ConnEvent::Credential(u) => out.credentials.push(u),
            }
        }
        while let Ok(ev) = self.term_rx.try_recv() {
            match ev {
                TermEvent::Title(t) => self.title = t.filter(|t| !t.trim().is_empty()),
                TermEvent::Bell => out.bell = true,
                TermEvent::ClipboardStore(s) => out.clipboard.push(s),
                TermEvent::ChildExit(code) => {
                    self.backend = Backend::None;
                    self.listener.set_writer(None);
                    self.state = ConnState::Closed {
                        error: code
                            .filter(|c| *c != 0)
                            .map(|c| format!("exited with code {c}")),
                    };
                    out.state_changed = true;
                }
            }
        }
        out
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        self.close_backend();
    }
}
