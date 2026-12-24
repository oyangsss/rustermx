//! Tab-management regression tests on the whole app: real frames on a
//! headless egui context, real SSH connections to an in-process server on
//! 127.0.0.1. The server counts connections and PTY resizes, so the tests can
//! prove that New Tab, hiding, reordering, splitting and zooming never open
//! (or drop) a connection.

use russh::server::{self, Auth, Msg, Server as _, Session};
use russh::{Channel, ChannelId};
use rustermx::app::{Bootstrap, RustermXApp};
use rustermx::core::session::{AuthMethod, Protocol, SessionConfig};
use rustermx::core::settings::{CredentialStorage, HostKeyPolicy, StartupBehavior};
use rustermx::core::workspace::{SplitDir, TabKind};
use rustermx::terminal::session::{ConnState, PromptAnswer, PromptKind};
use rustermx::ui::actions::Action;
use rustermx::utils::clipboard::{Answer, Target};
use rustermx::utils::paths::AppPaths;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

use eframe::egui;

#[path = "support/sftp_server.rs"]
mod sftp_server;

// ----- test server ------------------------------------------------------------------

#[derive(Default)]
struct Counters {
    connections: AtomicU32,
    resizes: AtomicU32,
    /// Columns × rows of the last pty-req / window-change.
    last_size: Mutex<Option<(u32, u32)>>,
    /// Refuse every password from now on.
    refuse: std::sync::atomic::AtomicBool,
    /// Shells kept in tmux by name; `None`: the server has no tmux.
    tmux: Mutex<Option<std::collections::BTreeSet<String>>>,
}

#[derive(Clone, Default)]
struct Srv {
    counters: Arc<Counters>,
    /// Folder served over SFTP.
    root: Option<PathBuf>,
    channels: Arc<Mutex<std::collections::HashMap<ChannelId, Channel<Msg>>>>,
    /// Channels that belong to SFTP, not to the echoing shell.
    files: Arc<Mutex<std::collections::HashSet<ChannelId>>>,
}

impl server::Server for Srv {
    type Handler = Self;
    fn new_client(&mut self, _: Option<SocketAddr>) -> Self {
        self.counters.connections.fetch_add(1, Ordering::SeqCst);
        Self {
            channels: Arc::default(),
            files: Arc::default(),
            ..self.clone()
        }
    }
}

impl server::Handler for Srv {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        let refuse = self.counters.refuse.load(Ordering::SeqCst);
        Ok(if user == "tester" && password == "secret" && !refuse {
            Auth::Accept
        } else {
            Auth::reject()
        })
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: server::ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channels.lock().unwrap().insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        id: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let channel = self.channels.lock().unwrap().remove(&id);
        match (name, channel, self.root.clone()) {
            ("sftp", Some(channel), Some(root)) => {
                self.files.lock().unwrap().insert(id);
                session.channel_success(id)?;
                let handler = sftp_server::FsSftp::new(root, Arc::default());
                tokio::spawn(russh_sftp::server::run(channel.into_stream(), handler));
            }
            _ => session.channel_failure(id)?,
        }
        Ok(())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        _term: &str,
        cols: u32,
        rows: u32,
        _pw: u32,
        _ph: u32,
        _modes: &[(russh::Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        *self.counters.last_size.lock().unwrap() = Some((cols, rows));
        session.channel_success(channel)?;
        Ok(())
    }

    async fn window_change_request(
        &mut self,
        _channel: ChannelId,
        cols: u32,
        rows: u32,
        _pw: u32,
        _ph: u32,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.counters.resizes.fetch_add(1, Ordering::SeqCst);
        *self.counters.last_size.lock().unwrap() = Some((cols, rows));
        Ok(())
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        // A channel that is kept but not read stops the connection.
        self.channels.lock().unwrap().remove(&channel);
        session.channel_success(channel)?;
        session.data(channel, b"WELCOME\r\n$ ".to_vec())?;
        Ok(())
    }

    /// Plays the part of `sh` and tmux for the commands RustermX runs.
    async fn exec_request(
        &mut self,
        channel: ChannelId,
        command: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channels.lock().unwrap().remove(&channel);
        let command = String::from_utf8_lossy(command).into_owned();
        let name: String = command
            .split_once("rustermx-")
            .map(|(_, r)| r.chars().take_while(char::is_ascii_hexdigit).collect())
            .expect("a shell name");
        session.channel_success(channel)?;
        let mut tmux = self.counters.tmux.lock().unwrap();
        let mut answer = String::new();
        if command.contains("new-session") {
            let new = tmux.as_mut().expect("tmux").insert(name);
            let text = if new { "WELCOME" } else { "RESUMED" };
            session.data(channel, format!("{text}\r\n$ ").into_bytes())?;
            return Ok(());
        } else if command.contains("kill-session") {
            tmux.as_mut().expect("tmux").remove(&name);
        } else {
            answer = match &*tmux {
                None => "rustermx:none\n",
                Some(t) if t.contains(&name) => "rustermx:running\n",
                Some(_) => "rustermx:new\n",
            }
            .into();
        }
        session.data(channel, answer.into_bytes())?;
        session.exit_status_request(channel, 0)?;
        session.eof(channel)?;
        session.close(channel)?;
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if self.files.lock().unwrap().contains(&channel) {
            return Ok(());
        }
        if data == [4] {
            // Ctrl+D: the shell ends.
            session.exit_status_request(channel, 0)?;
            session.eof(channel)?;
            session.close(channel)?;
            return Ok(());
        }
        session.data(channel, data.to_vec())?;
        Ok(())
    }
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// Starts a server on its own runtime (the app has its own); returns its
/// address, its counters and the runtime that keeps it alive.
fn start_server() -> (SocketAddr, Arc<Counters>, tokio::runtime::Runtime) {
    start_server_at("127.0.0.1:0".parse().unwrap())
}

fn start_server_at(at: SocketAddr) -> (SocketAddr, Arc<Counters>, tokio::runtime::Runtime) {
    start_server_with(at, None)
}

fn start_server_with(
    at: SocketAddr,
    root: Option<PathBuf>,
) -> (SocketAddr, Arc<Counters>, tokio::runtime::Runtime) {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let key = russh::keys::load_secret_key(fixture("host_ed25519"), None).unwrap();
    let config = Arc::new(server::Config {
        keys: vec![key],
        auth_rejection_time: Duration::from_millis(10),
        auth_rejection_time_initial: Some(Duration::ZERO),
        inactivity_timeout: Some(Duration::from_secs(120)),
        ..Default::default()
    });
    let listener = rt.block_on(tokio::net::TcpListener::bind(at)).unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = Srv {
        root,
        ..Default::default()
    };
    let counters = srv.counters.clone();
    rt.spawn(async move {
        let mut s = srv;
        let _ = s.run_on_socket(config, &listener).await;
    });
    (addr, counters, rt)
}

// ----- app harness --------------------------------------------------------------------

const SCREEN: egui::Vec2 = egui::vec2(1400.0, 900.0);

fn boot(root: &Path) -> Bootstrap {
    let mut boot = Bootstrap::load(AppPaths::at(root, true));
    // Nothing reaches the OS credential store from a test.
    boot.settings.security.credentials = CredentialStorage::Never;
    boot.settings.ssh.host_key_policy = HostKeyPolicy::Ask;
    boot
}

/// One frame of `app` without a window.
fn run_frame(ctx: &egui::Context, app: &mut RustermXApp, input: egui::RawInput) {
    let mut input = input;
    // What eframe calls before each frame.
    app.clipboard_keys(ctx, &mut input);
    let mut out = ctx.run_ui(input, |ui| app.run_frame(ui));
    // No renderer: the texture updates are dropped on purpose.
    out.textures_delta.clear();
}

struct Harness {
    app: RustermXApp,
    ctx: egui::Context,
    started: Instant,
    /// Events for the next frame.
    events: Vec<egui::Event>,
    /// Passwords typed so far.
    passwords: usize,
    dir: tempfile::TempDir,
}

impl Harness {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut b = boot(dir.path());
        // Start without the welcome tab, so tab counts are the test's own.
        b.settings.general.startup = StartupBehavior::Blank;
        let app = RustermXApp::with_context(ctx.clone(), b);
        Self {
            app,
            ctx,
            started: Instant::now(),
            events: Vec::new(),
            passwords: 0,
            dir,
        }
    }

    fn frame(&mut self) {
        // Prompts are answered here, as the user would in the dialog.
        for sess in self.app.terminals.values_mut() {
            while let Some(p) = sess.prompts.pop_front() {
                self.passwords += usize::from(matches!(p.kind, PromptKind::Secret { .. }));
                let a = match &p.kind {
                    PromptKind::HostKey { .. } => PromptAnswer::TrustOnce,
                    PromptKind::Secret { .. } => {
                        PromptAnswer::Values(vec![Zeroizing::new("secret".to_string())])
                    }
                    _ => PromptAnswer::Cancel,
                };
                p.answer(a);
            }
        }
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN)),
            time: Some(self.started.elapsed().as_secs_f64()),
            events: std::mem::take(&mut self.events),
            ..Default::default()
        };
        run_frame(&self.ctx, &mut self.app, input);
    }

    /// Lets a changed terminal size take effect (it waits until it is stable).
    fn settle(&mut self) {
        for _ in 0..4 {
            self.frame();
            std::thread::sleep(Duration::from_millis(30));
        }
        self.frame();
    }

    fn act(&mut self, a: Action) {
        self.app.actions.push(a);
        self.frame();
        self.frame();
        self.settle();
    }

    /// Runs frames until `done` holds (fails after 20 s).
    fn until(&mut self, what: &str, done: impl Fn(&RustermXApp) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !done(&self.app) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            self.frame();
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    fn add_session(&mut self, addr: SocketAddr, name: &str) -> uuid::Uuid {
        let mut s = SessionConfig::new(name, Protocol::Ssh);
        s.host = "127.0.0.1".into();
        s.port = addr.port();
        s.username = "tester".into();
        s.auth = AuthMethod::Password;
        s.connect_timeout_secs = 10;
        s.keepalive_secs = 0;
        self.app.sessions.add(s)
    }

    /// Opens `session` in a new tab and waits until it is connected.
    fn open_connected(&mut self, session: uuid::Uuid) -> u64 {
        self.act(Action::OpenSession(session));
        let id = self.app.workspace.active_id().expect("a tab opened");
        self.until("the connection", |app| connected(app, id));
        // Let the first layout settle (the terminal sends its real size).
        self.settle();
        id
    }

    fn connected(&self, id: u64) -> bool {
        connected(&self.app, id)
    }
}

fn connected(app: &RustermXApp, id: u64) -> bool {
    app.terminals
        .get(&id)
        .is_some_and(|t| t.state == ConnState::Connected)
}

fn wait_for(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(15));
    }
}

fn ctrl_wheel(notches: f32, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::vec2(0.0, notches),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers,
    }
}

// ----- tests ------------------------------------------------------------------------------

#[test]
fn new_tab_opens_an_empty_page_without_connecting() {
    let (addr, counters, _rt) = start_server();
    let mut h = Harness::new();
    let session = h.add_session(addr, "server");
    let ssh = h.open_connected(session);
    assert_eq!(counters.connections.load(Ordering::SeqCst), 1);

    // The old bug: New Tab duplicated (and reconnected) the active session.
    h.act(Action::NewTab);
    h.act(Action::NewTab);
    assert_eq!(h.app.workspace.tabs().len(), 3);
    let active = h.app.workspace.active().unwrap();
    assert_eq!(active.kind, TabKind::NewTab);
    assert_ne!(active.id, ssh);
    assert_eq!(h.app.terminals.len(), 1, "no terminal for the new tabs");
    for _ in 0..20 {
        h.frame();
    }
    assert_eq!(
        counters.connections.load(Ordering::SeqCst),
        1,
        "New Tab must not connect"
    );
    assert!(h.connected(ssh), "the existing tab keeps its connection");

    // Duplicate is the explicit way to get a second, independent connection.
    h.act(Action::DuplicateTab(ssh));
    let dup = h.app.workspace.active_id().unwrap();
    assert_ne!(dup, ssh);
    h.until("the duplicate's connection", |app| connected(app, dup));
    assert_eq!(counters.connections.load(Ordering::SeqCst), 2);
    assert!(h.connected(ssh));
}

#[test]
fn landing_page_choice_fills_that_tab() {
    let (addr, counters, _rt) = start_server();
    let mut h = Harness::new();
    let session = h.add_session(addr, "server");
    h.act(Action::NewTab);
    let landing = h.app.workspace.active_id().unwrap();
    let before = h.app.workspace.len();
    h.act(Action::OpenSessionIn {
        session,
        tab: Some(landing),
    });
    assert_eq!(h.app.workspace.len(), before, "no extra tab");
    assert_eq!(
        h.app.workspace.get(landing).unwrap().kind,
        TabKind::Session(session)
    );
    h.until("the connection", |app| connected(app, landing));
    assert_eq!(counters.connections.load(Ordering::SeqCst), 1);
}

#[test]
fn hidden_tabs_keep_their_connection() {
    let (addr, counters, _rt) = start_server();
    let mut h = Harness::new();
    let session = h.add_session(addr, "server");
    let a = h.open_connected(session);
    let b = h.open_connected(session);
    assert_eq!(counters.connections.load(Ordering::SeqCst), 2);

    h.act(Action::HideTab(b));
    assert!(h.app.workspace.get(b).unwrap().is_hidden());
    assert_eq!(
        h.app.workspace.active_id(),
        Some(a),
        "another tab takes over"
    );
    h.act(Action::HideTab(a));
    assert_eq!(h.app.workspace.active_id(), None, "landing page shows");
    for _ in 0..20 {
        h.frame();
    }
    assert!(h.connected(a) && h.connected(b), "hiding never disconnects");
    assert_eq!(h.app.workspace.len(), 2, "hidden tabs are not closed");

    // Output of a hidden tab's connection still arrives.
    h.app.terminals[&b].write(b"still-here".to_vec());
    h.until("the echo", |app| {
        rustermx::terminal::emulator::screen_text(&app.terminals[&b].term).contains("still-here")
    });

    h.act(Action::ShowAllTabs);
    assert_eq!(h.app.workspace.hidden().count(), 0);
    assert!(h.connected(a) && h.connected(b));
    assert_eq!(counters.connections.load(Ordering::SeqCst), 2);
}

#[test]
fn reordering_and_split_keep_connections() {
    let (addr, counters, _rt) = start_server();
    let mut h = Harness::new();
    let session = h.add_session(addr, "server");
    let a = h.open_connected(session);
    let b = h.open_connected(session);
    let c = h.open_connected(session);

    h.act(Action::MoveTab { id: c, to: 0 });
    let order: Vec<u64> = h.app.workspace.tabs().iter().map(|t| t.id).collect();
    assert_eq!(order, vec![c, a, b]);

    // Two panes, each its own terminal; both stay connected.
    h.act(Action::ActivateTab(a));
    h.act(Action::OpenInSplit(b, SplitDir::Vertical));
    let (first, second) = h.app.workspace.panes().expect("split view");
    assert_eq!((first, second), (a, b));
    for _ in 0..6 {
        h.frame();
    }
    // Each pane got roughly half the width.
    let full = h.app.terminals[&c].size.cols;
    let half = h.app.terminals[&a].size.cols;
    assert!(half < full, "pane terminal is narrower ({half} vs {full})");

    h.act(Action::ClosePane(b));
    assert!(h.app.workspace.panes().is_none());
    assert!(
        h.app.workspace.get(b).is_some(),
        "closing a pane keeps the tab"
    );
    for id in [a, b, c] {
        assert!(h.connected(id), "tab {id} still connected");
    }
    assert_eq!(counters.connections.load(Ordering::SeqCst), 3);
}

#[test]
fn zoom_resizes_the_pty_without_reconnecting() {
    let (addr, counters, _rt) = start_server();
    let mut h = Harness::new();
    let session = h.add_session(addr, "server");
    let id = h.open_connected(session);
    // The SFTP pane opens beside the terminal shortly after login; wait
    // until the layout (and so the grid size) has stopped changing.
    let mut stable = 0;
    let mut last = h.app.terminals[&id].size;
    while stable < 10 {
        h.frame();
        std::thread::sleep(Duration::from_millis(15));
        let now = h.app.terminals[&id].size;
        stable = if now == last { stable + 1 } else { 0 };
        last = now;
    }
    let before = h.app.terminals[&id].size;
    wait_for("the initial size at the server", || {
        *counters.last_size.lock().unwrap()
            == Some((u32::from(before.cols), u32::from(before.rows)))
    });
    let resizes = counters.resizes.load(Ordering::SeqCst);

    // Ctrl+wheel over the terminal (left of the SFTP pane).
    h.events
        .push(egui::Event::PointerMoved(egui::pos2(500.0, 500.0)));
    h.frame();
    for _ in 0..4 {
        h.events.push(ctrl_wheel(1.0, egui::Modifiers::COMMAND));
        h.frame();
    }
    h.settle();
    let size = h.app.workspace.get(id).unwrap().font_size;
    assert_eq!(size, Some(17.0), "four notches of 1 px from 13.5 px");
    let after = h.app.terminals[&id].size;
    assert!(
        after.cols < before.cols && after.rows < before.rows,
        "bigger font, fewer cells: {before:?} -> {after:?}"
    );
    wait_for("the window-change at the server", || {
        *counters.last_size.lock().unwrap() == Some((u32::from(after.cols), u32::from(after.rows)))
    });
    assert!(counters.resizes.load(Ordering::SeqCst) > resizes);
    assert!(h.connected(id));
    assert_eq!(
        counters.connections.load(Ordering::SeqCst),
        1,
        "no reconnect"
    );

    // A plain wheel scrolls; it does not zoom.
    h.events.push(ctrl_wheel(1.0, egui::Modifiers::NONE));
    h.frame();
    assert_eq!(h.app.workspace.get(id).unwrap().font_size, Some(17.0));

    // Zoom is clamped to the configured range and resets to the default.
    h.act(Action::Zoom {
        tab: Some(id),
        steps: 100.0,
    });
    assert_eq!(h.app.workspace.get(id).unwrap().font_size, Some(32.0));
    h.act(Action::ResetZoom(Some(id)));
    for _ in 0..3 {
        h.frame();
    }
    assert_eq!(h.app.workspace.get(id).unwrap().font_size, None);
    assert_eq!(h.app.terminals[&id].size.cols, before.cols);
    assert_eq!(counters.connections.load(Ordering::SeqCst), 1);
}

#[test]
fn zoom_is_per_tab_unless_set_global() {
    let (addr, _counters, _rt) = start_server();
    let mut h = Harness::new();
    let session = h.add_session(addr, "server");
    let a = h.open_connected(session);
    let b = h.open_connected(session);
    h.act(Action::Zoom {
        tab: Some(b),
        steps: 2.0,
    });
    assert_eq!(h.app.workspace.get(b).unwrap().font_size, Some(15.0));
    assert_eq!(h.app.workspace.get(a).unwrap().font_size, None);
    assert_eq!(h.app.settings.terminal.font_size, 13.5);

    h.app.settings.terminal.zoom.scope = rustermx::core::settings::ZoomScope::Global;
    h.act(Action::Zoom {
        tab: Some(a),
        steps: 1.0,
    });
    assert_eq!(h.app.settings.terminal.font_size, 14.0);
    assert_eq!(h.app.workspace.get(a).unwrap().font_size, None);
    assert_eq!(
        h.app.workspace.get(b).unwrap().font_size,
        None,
        "global zoom applies to every tab"
    );
}

#[test]
fn workspace_survives_a_restart_without_reconnecting() {
    let (addr, counters, _rt) = start_server();
    let mut h = Harness::new();
    h.app.settings.general.startup = StartupBehavior::RestoreTabs;
    let session = h.add_session(addr, "server");
    let a = h.open_connected(session);
    let b = h.open_connected(session);
    h.act(Action::NewTab);
    h.act(Action::SetPinned(b, true));
    h.act(Action::RenameTab(a, Some("build box".into())));
    h.act(Action::Zoom {
        tab: Some(a),
        steps: 3.0,
    });
    h.act(Action::HideTab(a));
    h.act(Action::ActivateTab(b));
    h.app.sessions.save().unwrap();
    h.app.settings.save(&h.app.paths.settings_file()).unwrap();
    h.app.state.save(&h.app.paths.state_file()).unwrap();
    let connections = counters.connections.load(Ordering::SeqCst);

    // A second app on the same folder.
    let ctx = egui::Context::default();
    let mut app = RustermXApp::with_context(ctx.clone(), boot(h.dir.path()));
    run_frame(
        &ctx,
        &mut app,
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN)),
            ..Default::default()
        },
    );
    let tabs = app.workspace.tabs();
    assert_eq!(tabs.len(), 3);
    // Pinned tabs come first.
    assert_eq!(tabs[0].kind, TabKind::Session(session));
    assert!(tabs[0].pinned);
    let hidden = tabs.iter().find(|t| t.is_hidden()).expect("hidden tab");
    assert_eq!(hidden.title.as_deref(), Some("build box"));
    assert_eq!(hidden.font_size, Some(16.0));
    assert!(tabs.iter().any(|t| t.kind == TabKind::NewTab));
    assert_eq!(app.workspace.active().map(|t| t.pinned), Some(true));
    assert!(
        app.terminals.is_empty(),
        "restored tabs are not reconnected"
    );
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(counters.connections.load(Ordering::SeqCst), connections);
}

// ----- clipboard, paste and the context menu ----------------------------------------------

const CTRL: egui::Modifiers = egui::Modifiers {
    ctrl: true,
    command: true,
    ..egui::Modifiers::NONE
};
const CTRL_SHIFT: egui::Modifiers = egui::Modifiers {
    shift: true,
    ..CTRL
};

fn key(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn screen(app: &RustermXApp, tab: u64) -> String {
    rustermx::terminal::emulator::screen_text(&app.terminals[&tab].term)
}

impl Harness {
    fn press(&mut self, k: egui::Key, m: egui::Modifiers) {
        self.events.push(key(k, m));
        self.frame();
        self.frame();
    }

    fn click(&mut self, pos: egui::Pos2, button: egui::PointerButton) {
        for pressed in [true, false] {
            self.events.push(egui::Event::PointerMoved(pos));
            self.events.push(egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            self.frame();
        }
        self.frame();
    }

    /// What is on the clipboard.
    fn clipboard(&mut self) -> String {
        self.app.clipboard.read(Target::Terminal(0)).unwrap();
        loop {
            if let Some(a) = self.app.clipboard.poll().pop() {
                match a {
                    Answer::Text(_, t) => return t,
                    other => panic!("{other:?}"),
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn open_terminal(&mut self, addr: SocketAddr) -> u64 {
        let session = self.add_session(addr, "server");
        let tab = self.open_connected(session);
        self.until("the prompt", |app| screen(app, tab).contains("WELCOME"));
        // The harness answers prompts without their dialog, which would
        // hand the keyboard back.
        self.app.terminals.get_mut(&tab).unwrap().focus_requested = true;
        self.until("terminal focus", |app| app.view.terminal_focused);
        tab
    }
}

#[test]
fn copy_and_paste_shortcuts_work_in_a_terminal() {
    let (addr, _counters, _rt) = start_server();
    let mut h = Harness::new();
    let tab = h.open_terminal(addr);
    for (n, (paste, m)) in [
        (egui::Key::Insert, egui::Modifiers::SHIFT),
        (egui::Key::V, CTRL_SHIFT),
    ]
    .into_iter()
    .enumerate()
    {
        let text = format!("pasted-{n}");
        h.app.clipboard.write(text.clone());
        h.press(paste, m);
        h.until("the pasted text", |app| screen(app, tab).contains(&text));
    }
    for (copy, m) in [(egui::Key::Insert, CTRL), (egui::Key::C, CTRL_SHIFT)] {
        h.app.clipboard.write("before".into());
        rustermx::ui::terminal_view::select_all(&h.app.terminals[&tab]);
        h.press(copy, m);
        assert!(h.clipboard().contains("$ pasted-0pasted-1"));
    }
}

#[test]
fn ctrl_c_and_ctrl_v_belong_to_the_shell_unless_chosen() {
    let (addr, _counters, _rt) = start_server();
    let mut h = Harness::new();
    let tab = h.open_terminal(addr);
    h.app.clipboard.write("from-clipboard".into());
    h.press(egui::Key::V, CTRL);
    for _ in 0..20 {
        h.frame();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!screen(&h.app, tab).contains("from-clipboard"));
    h.app.settings.terminal.ctrl_v_pastes = true;
    h.press(egui::Key::V, CTRL);
    h.until("the pasted text", |app| {
        screen(app, tab).contains("from-clipboard")
    });
    // With the option, Ctrl+C copies a selection and clears it.
    h.app.settings.terminal.ctrl_c_copies = true;
    rustermx::ui::terminal_view::select_all(&h.app.terminals[&tab]);
    h.press(egui::Key::C, CTRL);
    assert!(!rustermx::ui::terminal_view::has_selection(
        &h.app.terminals[&tab]
    ));
}

#[test]
fn several_lines_are_confirmed_without_bracketed_paste() {
    let (addr, _counters, _rt) = start_server();
    let mut h = Harness::new();
    let tab = h.open_terminal(addr);
    h.app.clipboard.write("first\r\nsecond\r\n".into());
    h.press(egui::Key::Insert, egui::Modifiers::SHIFT);
    h.until("the question", |app| app.view.paste_prompt.is_some());
    h.frame();
    h.press(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(h.app.view.paste_prompt.is_none());
    assert!(!screen(&h.app, tab).contains("first"), "cancelled");

    h.until("terminal focus", |app| app.view.terminal_focused);
    h.press(egui::Key::Insert, egui::Modifiers::SHIFT);
    h.until("the question", |app| app.view.paste_prompt.is_some());
    h.frame();
    h.frame();
    // The Paste button has the keyboard focus.
    h.press(egui::Key::Enter, egui::Modifiers::NONE);
    h.until("the pasted text", |app| screen(app, tab).contains("second"));

    // A program with bracketed paste is not asked about.
    let mut feeder = rustermx::terminal::emulator::Feeder::default();
    feeder.feed(&h.app.terminals[&tab].term, b"\x1b[?2004h");
    h.app.clipboard.write("third\nfourth".into());
    h.until("terminal focus", |app| app.view.terminal_focused);
    h.press(egui::Key::Insert, egui::Modifiers::SHIFT);
    h.until("the pasted text", |app| screen(app, tab).contains("fourth"));
    assert!(h.app.view.paste_prompt.is_none());
}

#[test]
fn a_megabyte_is_pasted_without_stalling_and_can_be_cancelled() {
    let (addr, _counters, _rt) = start_server();
    let mut h = Harness::new();
    let tab = h.open_terminal(addr);
    h.app.settings.terminal.paste.confirm_large = false;
    h.app.settings.terminal.paste.confirm_multiline = false;
    let mut text = "x".repeat(1024 * 1024);
    // On a line of its own, so it is not split at the edge.
    text.push_str("\nTHE-END");
    // The server echoes everything, so both directions are busy at once.
    h.app.request_paste(tab, &text);
    let mut slowest = Duration::ZERO;
    let deadline = Instant::now() + Duration::from_secs(15);
    while !screen(&h.app, tab).contains("THE-END") {
        assert!(
            Instant::now() < deadline,
            "the paste did not arrive: {:?}\n{}",
            h.app.terminals[&tab].pasting(),
            screen(&h.app, tab)
        );
        let t = Instant::now();
        h.frame();
        slowest = slowest.max(t.elapsed());
        std::thread::sleep(Duration::from_millis(5));
    }
    println!("slowest frame during a 1 MB paste: {slowest:?}");
    assert!(slowest < Duration::from_millis(500), "{slowest:?}");
    h.until("the end of the paste", |app| {
        app.terminals[&tab].pasting().is_none()
    });

    h.app
        .request_paste(tab, &text.replace("THE-END", "NOT-SENT").repeat(20));
    h.press(egui::Key::Escape, egui::Modifiers::NONE);
    // At once, whatever the server is doing.
    assert!(h.app.terminals[&tab].pasting().is_none());
    // The terminal still works.
    h.app.request_paste(tab, "still-alive");
    h.until("text after the cancel", |app| {
        // It follows the cancelled text and may wrap at the edge.
        screen(app, tab).replace('\n', "").contains("still-alive")
    });
    assert!(!screen(&h.app, tab).contains("NOT-SENT"));
}

#[test]
fn right_click_follows_the_setting_and_the_menu_uses_the_keyboard() {
    use rustermx::core::settings::RightClick;
    let (addr, _counters, _rt) = start_server();
    let mut h = Harness::new();
    let tab = h.open_terminal(addr);
    let middle = egui::pos2(800.0, 500.0);
    let menu_open = |h: &Harness| egui::Popup::is_any_open(&h.ctx);

    h.click(middle, egui::PointerButton::Secondary);
    assert!(menu_open(&h));
    // Esc closes it and gives the keyboard back to the terminal.
    h.press(egui::Key::Escape, egui::Modifiers::NONE);
    h.frame();
    assert!(!menu_open(&h));
    h.until("terminal focus", |app| app.view.terminal_focused);

    // "s" goes to Select all, Enter runs it.
    h.click(middle, egui::PointerButton::Secondary);
    h.events.push(egui::Event::Text("s".into()));
    h.frame();
    h.frame();
    h.press(egui::Key::Enter, egui::Modifiers::NONE);
    assert!(rustermx::ui::terminal_view::has_selection(
        &h.app.terminals[&tab]
    ));
    h.frame();
    assert!(!menu_open(&h));

    h.app.settings.terminal.right_click = RightClick::Paste;
    h.app.clipboard.write("by-right-click".into());
    h.click(middle, egui::PointerButton::Secondary);
    assert!(!menu_open(&h));
    h.until("the pasted text", |app| {
        screen(app, tab).contains("by-right-click")
    });
}

#[test]
fn a_resize_reaches_the_server_once_it_settles() {
    let (addr, counters, _rt) = start_server();
    let mut h = Harness::new();
    let tab = h.open_terminal(addr);
    std::thread::sleep(Duration::from_millis(100));
    h.frame();
    let before = counters.resizes.load(Ordering::SeqCst);
    let size = h.app.terminals[&tab].size;
    // The sidebar slides out: the terminal gets wider in every frame.
    h.app.settings.appearance.show_sidebar = false;
    for _ in 0..12 {
        h.frame();
        std::thread::sleep(Duration::from_millis(16));
    }
    h.until("the new size", |app| {
        app.terminals[&tab].size.cols > size.cols
    });
    std::thread::sleep(Duration::from_millis(200));
    h.frame();
    std::thread::sleep(Duration::from_millis(200));
    let steps = counters.resizes.load(Ordering::SeqCst) - before;
    assert!(steps <= 2, "{steps} resizes for one change");
}

#[test]
fn copy_and_paste_work_in_a_local_shell() {
    let mut h = Harness::new();
    h.act(Action::OpenLocalShell);
    let tab = h.app.workspace.active_id().unwrap();
    h.until("the local shell", |app| {
        connected(app, tab) && !screen(app, tab).trim().is_empty()
    });
    h.app.terminals.get_mut(&tab).unwrap().focus_requested = true;
    h.until("terminal focus", |app| app.view.terminal_focused);
    h.app.clipboard.write("echo local-0".into());
    h.press(egui::Key::Insert, egui::Modifiers::SHIFT);
    h.until("the pasted text", |app| {
        screen(app, tab).contains("echo local-0")
    });
    h.app.clipboard.write("local-1".into());
    h.press(egui::Key::V, CTRL_SHIFT);
    h.until("the pasted text", |app| {
        screen(app, tab).contains("local-1")
    });
    for (copy, m) in [(egui::Key::Insert, CTRL), (egui::Key::C, CTRL_SHIFT)] {
        h.app.clipboard.write("before".into());
        rustermx::ui::terminal_view::select_all(&h.app.terminals[&tab]);
        h.press(copy, m);
        assert!(h.clipboard().contains("local-1"));
    }

    // A large paste is paced, keeps the window going and stops with Esc.
    h.app.settings.terminal.paste.confirm_large = false;
    h.app.request_paste(tab, &"x".repeat(1024 * 1024));
    let mut slowest = Duration::ZERO;
    for _ in 0..20 {
        let t = Instant::now();
        h.frame();
        slowest = slowest.max(t.elapsed());
        std::thread::sleep(Duration::from_millis(10));
    }
    let sent = h.app.terminals[&tab].pasting().expect("still pasting");
    println!("local: {sent:.2} sent, slowest frame {slowest:?}");
    assert!(slowest < Duration::from_millis(500), "{slowest:?}");
    h.press(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(h.app.terminals[&tab].pasting().is_none());
}

// ----- connecting again by itself ---------------------------------------------------------

/// The server is gone, as after a network failure: nothing is said goodbye.
fn drop_server(rt: tokio::runtime::Runtime) {
    rt.shutdown_timeout(Duration::from_secs(2));
}

fn retrying(app: &RustermXApp, tab: u64) -> Option<u32> {
    app.terminals[&tab].retry.as_ref().map(|r| r.attempt)
}

#[test]
fn a_lost_connection_comes_back_by_itself() {
    let (addr, _, rt) = start_server();
    let mut h = Harness::new();
    let tab = h.open_terminal(addr);
    let passwords = h.passwords;
    assert_eq!(passwords, 1);
    // A full-screen program is running.
    h.app.terminals[&tab].write(b"\x1b[?1049h\x1b[?1002h\x1b[?2004hEDITOR".to_vec());
    h.until("the program", |app| screen(app, tab).contains("EDITOR"));

    drop_server(rt);
    h.until("a second attempt", |app| retrying(app, tab) >= Some(2));
    assert!(!h.connected(tab));

    let (_, counters, _rt) = start_server_at(addr);
    h.until("the connection", |app| connected(app, tab));
    h.until("the new shell", |app| {
        let s = screen(app, tab);
        s.contains("reconnecting") && s.matches("WELCOME").count() == 2
    });
    assert_eq!(retrying(&h.app, tab), None);
    assert_eq!(counters.connections.load(Ordering::SeqCst), 1);
    // The password typed before is used again.
    assert_eq!(h.passwords, passwords);
    // One note, not one per attempt, on the normal screen.
    let s = screen(&h.app, tab);
    assert_eq!(s.matches("reconnecting").count(), 1);
    assert!(!s.contains("EDITOR"));
    let mode = *h.app.terminals[&tab].term.lock().mode();
    use alacritty_terminal::term::TermMode;
    assert!(!mode.intersects(TermMode::ALT_SCREEN | TermMode::MOUSE_MODE));
    assert!(!mode.contains(TermMode::BRACKETED_PASTE));
    h.app.terminals[&tab].write(b"works".to_vec());
    h.until("the echo", |app| screen(app, tab).contains("works"));
}

#[test]
fn a_lost_connection_returns_to_the_same_shell() {
    let (addr, counters, rt) = start_server();
    *counters.tmux.lock().unwrap() = Some(Default::default());
    let mut h = Harness::new();
    h.app.settings.ssh.resume_shell = true;
    let id = h.add_session(addr, "kept");
    let mut s = h.app.sessions.get(id).unwrap().clone();
    s.startup_command = "start-up".into();
    h.app.sessions.update(s);
    let tab = h.open_connected(id);
    h.until("the start-up command", |app| {
        screen(app, tab).contains("start-up")
    });
    let shells = counters.tmux.lock().unwrap().clone();
    assert_eq!(shells.as_ref().unwrap().len(), 1);

    drop_server(rt);
    h.until("a retry", |app| retrying(app, tab).is_some());
    let (_, counters, _rt) = start_server_at(addr);
    *counters.tmux.lock().unwrap() = shells.clone();
    h.until("the same shell", |app| {
        connected(app, tab) && screen(app, tab).contains("RESUMED")
    });
    let s = screen(&h.app, tab);
    assert_eq!(s.matches("WELCOME").count(), 1, "{s}");
    assert_eq!(s.matches("start-up").count(), 1, "runs once: {s}");
    assert_eq!(*counters.tmux.lock().unwrap(), shells);

    // Ending it on purpose leaves nothing on the server; connecting again
    // starts a new shell.
    h.act(Action::Disconnect(tab));
    wait_for("the shell to end", || {
        counters.tmux.lock().unwrap().as_ref().unwrap().is_empty()
    });
    h.act(Action::Connect(tab));
    h.until("a new shell", |app| {
        screen(app, tab).matches("WELCOME").count() == 2
    });
    assert_ne!(*counters.tmux.lock().unwrap(), shells);
}

#[test]
fn a_server_without_tmux_gets_a_plain_shell() {
    let (addr, _, _rt) = start_server();
    let mut h = Harness::new();
    h.app.settings.ssh.resume_shell = true;
    let tab = h.open_terminal(addr);
    h.until("the shell", |app| screen(app, tab).contains("WELCOME"));
    assert!(screen(&h.app, tab).contains("tmux was not found"));
}

#[test]
fn a_shell_that_ends_or_a_disconnect_is_not_undone() {
    let (addr, counters, rt) = start_server();
    let mut h = Harness::new();
    let tab = h.open_terminal(addr);
    h.app.terminals[&tab].write(vec![4u8]);
    h.until("the end", |app| !app.terminals[&tab].state.is_open());
    assert_eq!(retrying(&h.app, tab), None);

    h.act(Action::Connect(tab));
    h.until("the connection", |app| connected(app, tab));
    assert_eq!(counters.connections.load(Ordering::SeqCst), 2);
    drop_server(rt);
    h.until("a retry", |app| retrying(app, tab).is_some());
    h.act(Action::Disconnect(tab));
    let (_, counters, _rt) = start_server_at(addr);
    let until = Instant::now() + Duration::from_millis(2500);
    while Instant::now() < until {
        h.frame();
        std::thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(counters.connections.load(Ordering::SeqCst), 0);
    assert_eq!(
        h.app.terminals[&tab].state,
        ConnState::Closed { error: None }
    );
}

#[test]
fn a_refused_login_ends_the_attempts() {
    let (addr, _, rt) = start_server();
    let mut h = Harness::new();
    let tab = h.open_terminal(addr);
    drop_server(rt);
    h.until("a retry", |app| retrying(app, tab).is_some());
    let (_, counters, _rt) = start_server_at(addr);
    counters.refuse.store(true, Ordering::SeqCst);
    h.until("the refusal", |app| !app.terminals[&tab].state.is_open());
    assert_eq!(retrying(&h.app, tab), None);
    assert!(matches!(
        h.app.terminals[&tab].state,
        ConnState::Closed { error: Some(_) }
    ));
    assert_eq!(counters.connections.load(Ordering::SeqCst), 1);
}

#[test]
fn attempts_wait_while_locked() {
    let (addr, _, rt) = start_server();
    let mut h = Harness::new();
    let tab = h.open_terminal(addr);
    h.app.view.lock.locked = true;
    drop_server(rt);
    h.until("a retry", |app| retrying(app, tab).is_some());
    let (_, counters, _rt) = start_server_at(addr);
    let until = Instant::now() + Duration::from_millis(2500);
    while Instant::now() < until {
        h.frame();
        std::thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(counters.connections.load(Ordering::SeqCst), 0);
    h.app.view.lock.locked = false;
    h.until("the connection", |app| connected(app, tab));
}

#[test]
fn automatic_reconnect_can_be_switched_off() {
    let (addr, _, rt) = start_server();
    let mut h = Harness::new();
    h.app.settings.ssh.auto_reconnect = false;
    let tab = h.open_terminal(addr);
    drop_server(rt);
    h.until("the end", |app| !app.terminals[&tab].state.is_open());
    assert_eq!(retrying(&h.app, tab), None);
}

// ----- snippets, finished commands, forwardings, transfers -------------------------------

#[test]
fn a_snippet_asks_for_its_values_and_is_sent() {
    let (addr, _, _rt) = start_server();
    let mut h = Harness::new();
    let plain = rustermx::core::snippets::Snippet {
        name: "uptime".into(),
        command: "uptime".into(),
        ..Default::default()
    };
    let asks = rustermx::core::snippets::Snippet {
        name: "restart".into(),
        command: "systemctl restart {{service=nginx}}".into(),
        ..Default::default()
    };
    let (a, b) = (plain.id, asks.id);
    h.app.snippets.save(plain);
    h.app.snippets.save(asks);
    // Without a terminal nothing happens.
    h.act(Action::UseSnippet(a));
    let tab = h.open_terminal(addr);
    h.act(Action::UseSnippet(a));
    h.until("the snippet", |app| screen(app, tab).contains("$ uptime"));
    h.act(Action::UseSnippet(b));
    assert!(h.app.view.snippet_fill.is_some());
    assert!(!screen(&h.app, tab).contains("systemctl"));
    h.press(egui::Key::Enter, egui::Modifiers::NONE);
    h.until("the filled snippet", |app| {
        screen(app, tab).contains("systemctl restart nginx")
    });
    assert!(h.app.view.snippet_fill.is_none());
}

#[test]
fn a_long_command_in_another_tab_is_announced() {
    let (addr, _, _rt) = start_server();
    let mut h = Harness::new();
    h.app.settings.terminal.notify_after_secs = 1;
    let first = h.open_terminal(addr);
    let id = h.add_session(addr, "other");
    let second = h.open_connected(id);
    // The test server echoes, so the test plays the shell too.
    let run = |h: &mut Harness, tab: u64, ms: u64| {
        h.app.terminals[&tab].write(b"make\r".to_vec());
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            h.frame();
            std::thread::sleep(Duration::from_millis(15));
        }
        h.app.terminals[&tab].write(b"\n$ ".to_vec());
        let end = Instant::now() + Duration::from_millis(900);
        while Instant::now() < end {
            h.frame();
            std::thread::sleep(Duration::from_millis(15));
        }
    };
    // In view, or quick: no word about it.
    run(&mut h, second, 1_300);
    run(&mut h, first, 200);
    assert!(!h.app.terminals[&first].unseen_result);
    assert!(!h.app.terminals[&second].unseen_result);
    let toasts = h.app.toasts.len();
    run(&mut h, first, 1_300);
    assert!(h.app.terminals[&first].unseen_result);
    assert_eq!(h.app.toasts.len(), toasts + 1);
    // Looking at the tab clears its mark.
    h.act(Action::ActivateTab(first));
    assert!(!h.app.terminals[&first].unseen_result);
    // Switched off.
    h.act(Action::ActivateTab(second));
    h.app.settings.terminal.notify_finished = false;
    run(&mut h, first, 1_300);
    assert!(!h.app.terminals[&first].unseen_result);
}

#[test]
fn port_forwardings_come_back_with_the_connection() {
    use rustermx::core::forward::{ForwardKind, PortForward};
    use rustermx::ssh::forward::ForwardState;
    let (addr, _, rt) = start_server();
    let mut h = Harness::new();
    let id = h.add_session(addr, "tunnel");
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let mut s = h.app.sessions.get(id).unwrap().clone();
    s.forwards = vec![PortForward {
        kind: ForwardKind::Dynamic,
        listen_port: port,
        ..Default::default()
    }];
    h.app.sessions.update(s);
    let tab = h.open_connected(id);
    let active = move |app: &RustermXApp| {
        app.terminals[&tab]
            .forwards
            .first()
            .is_some_and(|(_, s)| *s == ForwardState::Active)
    };
    h.until("the forwarding", active);
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_ok());
    drop_server(rt);
    h.until("the failure", |app| retrying(app, tab).is_some());
    let (_, _, _rt) = start_server_at(addr);
    h.until("the connection", |app| connected(app, tab));
    h.until("the forwarding again", active);
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_ok());
}

#[test]
fn a_transfer_goes_on_after_the_tab_reconnected() {
    use rustermx::sftp::transfer::{Direction, JobState};
    let root = tempfile::tempdir().unwrap();
    let (addr, _, rt) = start_server_with(
        "127.0.0.1:0".parse().unwrap(),
        Some(root.path().to_path_buf()),
    );
    let mut h = Harness::new();
    let data: Vec<u8> = (0..48u32 << 20).map(|i| (i % 253) as u8).collect();
    let file = h.dir.path().join("big.bin");
    std::fs::write(&file, &data).unwrap();
    let tab = h.open_terminal(addr);
    h.app
        .transfers
        .add(tab, Direction::Upload, file, "/big.bin".into(), false);
    let moved = |app: &RustermXApp| {
        let p = &app.transfers.jobs[0].progress;
        p.done.load(Ordering::Relaxed)
    };
    // The file panel is closed: SFTP is opened for the transfer.
    h.until("progress", |app| moved(app) > 1 << 20);
    drop_server(rt);
    h.until("the job to wait", |app| {
        app.transfers.jobs[0].state == JobState::Waiting
    });
    let (_, _, _rt) = start_server_with(addr, Some(root.path().to_path_buf()));
    h.until("the transfer", |app| {
        !app.transfers.jobs[0].state.is_active()
    });
    let job = &h.app.transfers.jobs[0];
    assert_eq!(job.state, JobState::Done);
    assert!(job.progress.skipped.load(Ordering::Relaxed) > 0);
    assert!(std::fs::read(root.path().join("big.bin")).unwrap() == data);
}

#[test]
fn closing_a_tab_keeps_edits_that_were_not_sent() {
    use rustermx::sftp::edit::EditState;
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("a.conf"), "old").unwrap();
    std::fs::write(root.path().join("b.conf"), "old").unwrap();
    let (addr, _, _rt) = start_server_with(
        "127.0.0.1:0".parse().unwrap(),
        Some(root.path().to_path_buf()),
    );
    let mut h = Harness::new();
    // An "editor" that ends at once.
    h.app.settings.sftp.editor = Some(std::env::current_exe().unwrap().with_file_name("none"));
    let tab = h.open_terminal(addr);
    h.act(Action::ToggleFiles(tab));
    h.until("SFTP", |app| app.terminals[&tab].sftp.is_some());
    h.app.edit_remote(tab, "/a.conf");
    h.app.edit_remote(tab, "/b.conf");
    h.until("the files", |app| {
        app.edits.items.len() == 2 && app.edits.items.iter().all(|e| e.state == EditState::Synced)
    });
    let (a, b) = (
        h.app.edits.items[0].local.clone(),
        h.app.edits.items[1].local.clone(),
    );
    std::fs::write(&a, "saved").unwrap();
    h.until("the upload", |app| app.edits.items[0].saves == 1);
    assert_eq!(
        std::fs::read_to_string(root.path().join("a.conf")).unwrap(),
        "saved"
    );
    h.app.disconnect_tab(tab);
    std::fs::write(&b, "not sent").unwrap();
    h.settle();
    h.act(Action::CloseTab(tab));
    h.until("the end of editing", |app| app.edits.items.is_empty());
    assert!(!a.exists(), "the server has it");
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "not sent");
    assert_eq!(
        std::fs::read_to_string(root.path().join("b.conf")).unwrap(),
        "old"
    );
}

#[test]
fn the_file_panel_can_be_opened_while_connecting() {
    let root = tempfile::tempdir().unwrap();
    let (addr, _, _rt) = start_server_with(
        "127.0.0.1:0".parse().unwrap(),
        Some(root.path().to_path_buf()),
    );
    let mut h = Harness::new();
    let id = h.add_session(addr, "server");
    h.app.actions.push(Action::OpenSession(id));
    h.frame();
    let tab = h.app.workspace.active_id().unwrap();
    assert!(!h.connected(tab), "still connecting");
    h.app.actions.push(Action::ToggleFiles(tab));
    h.until("SFTP", |app| app.terminals[&tab].sftp.is_some());
}
