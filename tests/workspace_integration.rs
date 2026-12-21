//! Tab-management regression tests on the whole app: real frames on a
//! headless egui context, real SSH connections to an in-process server on
//! 127.0.0.1. The server counts connections and PTY resizes, so the tests can
//! prove that New Tab, hiding, reordering, splitting and zooming never open
//! (or drop) a connection.

use nexterm::app::{Bootstrap, NexTermApp};
use nexterm::core::session::{AuthMethod, Protocol, SessionConfig};
use nexterm::core::settings::{CredentialStorage, HostKeyPolicy, StartupBehavior};
use nexterm::core::workspace::{SplitDir, TabKind};
use nexterm::terminal::session::{ConnState, PromptAnswer, PromptKind};
use nexterm::ui::actions::Action;
use nexterm::utils::paths::AppPaths;
use russh::server::{self, Auth, Msg, Server as _, Session};
use russh::{Channel, ChannelId};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

use eframe::egui;

// ----- test server ------------------------------------------------------------------

#[derive(Default)]
struct Counters {
    connections: AtomicU32,
    resizes: AtomicU32,
    /// Columns × rows of the last pty-req / window-change.
    last_size: Mutex<Option<(u32, u32)>>,
}

#[derive(Clone, Default)]
struct Srv {
    counters: Arc<Counters>,
}

impl server::Server for Srv {
    type Handler = Self;
    fn new_client(&mut self, _: Option<SocketAddr>) -> Self {
        self.counters.connections.fetch_add(1, Ordering::SeqCst);
        self.clone()
    }
}

impl server::Handler for Srv {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        Ok(if user == "tester" && password == "secret" {
            Auth::Accept
        } else {
            Auth::reject()
        })
    }

    async fn channel_open_session(
        &mut self,
        _channel: Channel<Msg>,
        reply: server::ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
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
        session.channel_success(channel)?;
        session.data(channel, b"WELCOME\r\n$ ".to_vec())?;
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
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
    let listener = rt
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = Srv::default();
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
fn run_frame(ctx: &egui::Context, app: &mut NexTermApp, input: egui::RawInput) {
    let mut out = ctx.run_ui(input, |ui| app.run_frame(ui));
    // No renderer: the texture updates are dropped on purpose.
    out.textures_delta.clear();
}

struct Harness {
    app: NexTermApp,
    ctx: egui::Context,
    started: Instant,
    /// Events for the next frame.
    events: Vec<egui::Event>,
    dir: tempfile::TempDir,
}

impl Harness {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut b = boot(dir.path());
        // Start without the welcome tab, so tab counts are the test's own.
        b.settings.general.startup = StartupBehavior::Blank;
        let app = NexTermApp::with_context(ctx.clone(), b);
        Self {
            app,
            ctx,
            started: Instant::now(),
            events: Vec::new(),
            dir,
        }
    }

    fn frame(&mut self) {
        // Prompts are answered here, as the user would in the dialog.
        for sess in self.app.terminals.values_mut() {
            while let Some(p) = sess.prompts.pop_front() {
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

    fn act(&mut self, a: Action) {
        self.app.actions.push(a);
        self.frame();
        self.frame();
    }

    /// Runs frames until `done` holds (fails after 20 s).
    fn until(&mut self, what: &str, done: impl Fn(&NexTermApp) -> bool) {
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
        for _ in 0..4 {
            self.frame();
        }
        id
    }

    fn connected(&self, id: u64) -> bool {
        connected(&self.app, id)
    }
}

fn connected(app: &NexTermApp, id: u64) -> bool {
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
        nexterm::terminal::emulator::screen_text(&app.terminals[&b].term).contains("still-here")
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
    for _ in 0..4 {
        h.frame();
    }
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

    h.app.settings.terminal.zoom.scope = nexterm::core::settings::ZoomScope::Global;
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
    let mut app = NexTermApp::with_context(ctx.clone(), boot(h.dir.path()));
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
