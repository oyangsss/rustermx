//! End-to-end tests of the SSH engine against an in-process SSH server
//! (russh's server side) on 127.0.0.1. Nothing here touches the network or
//! the user's own known_hosts.

use russh::server::{self, Auth, Msg, Server as _, Session, VerifiedPublicKey};
use russh::{Channel, ChannelId, MethodKind, MethodSet};
use rustermx::core::session::{AuthMethod, Protocol, SessionConfig};
use rustermx::core::settings::HostKeyPolicy;
use rustermx::ssh::client::{self, SshParams};
use rustermx::ssh::known_hosts::KnownHosts;
use rustermx::terminal::emulator::{screen_text, GridSize};
use rustermx::terminal::session::{ConnState, PromptAnswer, PromptKind, TerminalSession};
use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

#[path = "support/sftp_server.rs"]
mod sftp_server;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

fn public_key(name: &str) -> russh::keys::PublicKey {
    russh::keys::load_public_key(fixture(name)).unwrap()
}

// ----- test server ------------------------------------------------------------

/// One handler per client connection; `shells` are the channels running the
/// fake shell (tunnel channels must not be echoed).
#[derive(Default)]
struct TestServer {
    shells: HashSet<ChannelId>,
    channels: std::collections::HashMap<ChannelId, Channel<Msg>>,
    /// Ports opened for remote forwardings.
    listeners: std::collections::HashMap<u32, tokio::task::AbortHandle>,
    /// Folder served over SFTP (SFTP is refused without one).
    sftp_root: Option<PathBuf>,
    modes: Arc<std::sync::Mutex<std::collections::HashMap<PathBuf, u32>>>,
}

impl server::Server for TestServer {
    type Handler = Self;
    fn new_client(&mut self, _: Option<SocketAddr>) -> Self {
        Self {
            sftp_root: self.sftp_root.clone(),
            modes: self.modes.clone(),
            ..Default::default()
        }
    }
}

impl server::Handler for TestServer {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        Ok(if user == "tester" && password == "secret" {
            Auth::Accept
        } else {
            // Like OpenSSH: a wrong password may be retried.
            Auth::Reject {
                proceed_with_methods: Some(MethodSet::from(
                    &[MethodKind::Password, MethodKind::PublicKey][..],
                )),
                partial_success: false,
            }
        })
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        let allowed = [
            public_key("client_ed25519.pub"),
            public_key("client_enc_ed25519.pub"),
        ];
        Ok(
            if user == "tester"
                && allowed
                    .iter()
                    .any(|k| k.key_data() == key.public_key.key_data())
            {
                Auth::Accept
            } else {
                Auth::reject()
            },
        )
    }

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        user: &str,
        _submethods: &str,
        response: Option<server::Response<'a>>,
    ) -> Result<Auth, Self::Error> {
        match response {
            None => Ok(Auth::Partial {
                name: "Two-factor".into(),
                instructions: "Enter the code".into(),
                prompts: vec![("Code: ".into(), false)].into(),
            }),
            Some(mut r) => {
                let ok = user == "tester" && r.next().is_some_and(|b| &*b == b"424242");
                Ok(if ok { Auth::Accept } else { Auth::reject() })
            }
        }
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: server::ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        channel_id: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let channel = self.channels.remove(&channel_id);
        match (name, self.sftp_root.clone(), channel) {
            ("sftp", Some(root), Some(channel)) => {
                session.channel_success(channel_id)?;
                let handler = sftp_server::FsSftp::new(root, self.modes.clone());
                tokio::spawn(russh_sftp::server::run(channel.into_stream(), handler));
            }
            _ => session.channel_failure(channel_id)?,
        }
        Ok(())
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: server::ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        let target = format!("{host}:{port}");
        reply.accept().await;
        tokio::spawn(async move {
            if let Ok(mut tcp) = tokio::net::TcpStream::connect(target).await {
                let mut stream = channel.into_stream();
                let _ = tokio::io::copy_bidirectional(&mut stream, &mut tcp).await;
            }
        });
        Ok(())
    }

    async fn tcpip_forward(
        &mut self,
        address: &str,
        port: &mut u32,
        session: &mut Session,
    ) -> Result<bool, Self::Error> {
        let (address, port, handle) = (address.to_string(), *port, session.handle());
        let Ok(listener) = tokio::net::TcpListener::bind((address.as_str(), port as u16)).await
        else {
            return Ok(false);
        };
        let task = tokio::spawn(async move {
            while let Ok((mut tcp, peer)) = listener.accept().await {
                let (address, handle) = (address.clone(), handle.clone());
                tokio::spawn(async move {
                    let opened = handle
                        .channel_open_forwarded_tcpip(
                            address,
                            port,
                            peer.ip().to_string(),
                            peer.port().into(),
                        )
                        .await;
                    if let Ok(c) = opened {
                        let mut stream = c.into_stream();
                        let _ = tokio::io::copy_bidirectional(&mut stream, &mut tcp).await;
                    }
                });
            }
        });
        self.listeners.insert(port, task.abort_handle());
        Ok(true)
    }

    async fn cancel_tcpip_forward(
        &mut self,
        _address: &str,
        port: u32,
        _session: &mut Session,
    ) -> Result<bool, Self::Error> {
        let task = self.listeners.remove(&port);
        if let Some(t) = &task {
            t.abort();
        }
        Ok(task.is_some())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        _term: &str,
        _cols: u32,
        _rows: u32,
        _pw: u32,
        _ph: u32,
        _modes: &[(russh::Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)?;
        Ok(())
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)?;
        self.shells.insert(channel);
        session.data(channel, b"WELCOME\r\n$ ".to_vec())?;
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if !self.shells.contains(&channel) {
            return Ok(());
        }
        if data.contains(&4) {
            // Ctrl+D: end the shell like a real one would.
            session.exit_status_request(channel, 0)?;
            session.eof(channel)?;
            session.close(channel)?;
            return Ok(());
        }
        let echo: Vec<u8> = data
            .iter()
            .flat_map(|&b| {
                if b == b'\r' {
                    vec![b'\r', b'\n']
                } else {
                    vec![b]
                }
            })
            .collect();
        session.data(channel, echo)?;
        Ok(())
    }
}

async fn start_server(host_key: &str) -> SocketAddr {
    serve(host_key, None).await
}

async fn serve(host_key: &str, sftp_root: Option<PathBuf>) -> SocketAddr {
    let key = russh::keys::load_secret_key(fixture(host_key), None).unwrap();
    let config = Arc::new(server::Config {
        keys: vec![key],
        auth_rejection_time: Duration::from_millis(10),
        auth_rejection_time_initial: Some(Duration::ZERO),
        inactivity_timeout: Some(Duration::from_secs(60)),
        ..Default::default()
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let mut s = TestServer {
            sftp_root,
            ..Default::default()
        };
        let _ = s.run_on_socket(config, &listener).await;
    });
    addr
}

// ----- client helpers -------------------------------------------------------------

fn config(addr: SocketAddr, auth: AuthMethod) -> SessionConfig {
    let mut s = SessionConfig::new("test", Protocol::Ssh);
    s.host = "127.0.0.1".into();
    s.port = addr.port();
    s.username = "tester".into();
    s.auth = auth;
    s.connect_timeout_secs = 10;
    s.keepalive_secs = 0;
    s
}

fn connect(chain: Vec<SessionConfig>, kh: &KnownHosts, policy: HostKeyPolicy) -> TerminalSession {
    let mut sess = TerminalSession::new(None, 1000);
    let events = sess.begin_connection();
    let params = SshParams {
        chain,
        known_hosts: kh.clone(),
        policy,
        size: GridSize::DEFAULT,
        secrets: sess.secrets.clone(),
        shell: true,
        open_sftp: false,
        resume: None,
        log: sess.log.clone(),
    };
    let tx = client::spawn(
        &tokio::runtime::Handle::current(),
        params,
        sess.term.clone(),
        events,
    );
    sess.attach_ssh(tx);
    sess
}

fn secret(s: &str) -> PromptAnswer {
    PromptAnswer::Values(vec![Zeroizing::new(s.to_string())])
}

/// Polls the session, answering prompts with `answer`, until `done` holds or
/// the connection closes. Returns every prompt seen.
async fn drive(
    sess: &mut TerminalSession,
    mut answer: impl FnMut(&PromptKind) -> PromptAnswer,
    done: impl Fn(&TerminalSession) -> bool,
) -> Vec<PromptKind> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut seen = Vec::new();
    loop {
        sess.poll();
        while let Some(p) = sess.prompts.pop_front() {
            seen.push(p.kind.clone());
            let a = answer(&p.kind);
            p.answer(a);
        }
        if done(sess) || !sess.state.is_open() {
            // What happened before the text appeared, such as the new state.
            sess.poll();
            return seen;
        }
        assert!(
            Instant::now() < deadline,
            "timed out in state {:?}",
            sess.state
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn shows(text: &'static str) -> impl Fn(&TerminalSession) -> bool {
    move |s| screen_text(&s.term).contains(text)
}

fn trust_and_password(k: &PromptKind) -> PromptAnswer {
    match k {
        PromptKind::HostKey { .. } => PromptAnswer::TrustAndSave,
        PromptKind::Secret { .. } => secret("secret"),
        _ => PromptAnswer::Cancel,
    }
}

// ----- tests ----------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn password_login_trusts_host_and_runs_shell() {
    let addr = start_server("host_ed25519").await;
    let dir = tempfile::tempdir().unwrap();
    let kh = KnownHosts::new(dir.path().join("known_hosts"), vec![]);

    let mut sess = connect(
        vec![config(addr, AuthMethod::Password)],
        &kh,
        HostKeyPolicy::Ask,
    );
    let prompts = drive(&mut sess, trust_and_password, shows("WELCOME")).await;
    assert_eq!(sess.state, ConnState::Connected);
    assert!(
        matches!(&prompts[0], PromptKind::HostKey { fingerprint, .. } if fingerprint.starts_with("SHA256:"))
    );
    assert!(matches!(
        &prompts[1],
        PromptKind::Secret { retry: false, .. }
    ));

    // Typed input reaches the server and its output reaches the screen.
    sess.write(b"hello world\r".to_vec());
    drive(&mut sess, |_| PromptAnswer::Cancel, shows("hello world")).await;

    // The key was recorded under [host]:port.
    let recorded = std::fs::read_to_string(dir.path().join("known_hosts")).unwrap();
    assert!(recorded.contains(&format!("[127.0.0.1]:{}", addr.port())));

    // Ctrl+D ends the remote shell: a normal close, not an error.
    sess.write(vec![4u8]);
    drive(&mut sess, |_| PromptAnswer::Cancel, |_| false).await;
    assert_eq!(sess.state, ConnState::Closed { error: None });

    // A second connection does not ask about the host key again.
    let mut again = connect(
        vec![config(addr, AuthMethod::Password)],
        &kh,
        HostKeyPolicy::Ask,
    );
    let prompts = drive(&mut again, trust_and_password, shows("WELCOME")).await;
    assert!(prompts
        .iter()
        .all(|p| !matches!(p, PromptKind::HostKey { .. })));
    again.disconnect();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wrong_password_is_retried() {
    let addr = start_server("host_ed25519").await;
    let dir = tempfile::tempdir().unwrap();
    let kh = KnownHosts::new(dir.path().join("kh"), vec![]);
    let mut sess = connect(
        vec![config(addr, AuthMethod::Password)],
        &kh,
        HostKeyPolicy::Ask,
    );
    let mut attempts = 0;
    let prompts = drive(
        &mut sess,
        |k| match k {
            PromptKind::HostKey { .. } => PromptAnswer::TrustOnce,
            PromptKind::Secret { .. } => {
                attempts += 1;
                secret(if attempts == 1 { "wrong" } else { "secret" })
            }
            _ => PromptAnswer::Cancel,
        },
        shows("WELCOME"),
    )
    .await;
    assert_eq!(sess.state, ConnState::Connected);
    assert!(matches!(
        prompts.last(),
        Some(PromptKind::Secret { retry: true, .. })
    ));
    // TrustOnce does not write known_hosts.
    assert!(!dir.path().join("kh").exists());
    sess.disconnect();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changed_host_key_is_refused() {
    let addr = start_server("host_ed25519").await;
    let dir = tempfile::tempdir().unwrap();
    let kh = KnownHosts::new(dir.path().join("kh"), vec![]);
    // Record a different ed25519 key for this host:port.
    kh.trust("127.0.0.1", addr.port(), &public_key("client_ed25519.pub"))
        .unwrap();

    let mut sess = connect(
        vec![config(addr, AuthMethod::Password)],
        &kh,
        HostKeyPolicy::Ask,
    );
    let prompts = drive(&mut sess, trust_and_password, |_| false).await;
    assert!(prompts.is_empty(), "must not offer to trust a changed key");
    match &sess.state {
        ConnState::Closed { error: Some(e) } => assert!(e.contains("CHANGED"), "{e}"),
        s => panic!("unexpected state {s:?}"),
    }
    let m = sess.mismatch.clone().expect("mismatch reported");
    assert!(m.in_own_file);
    assert_eq!(m.port, addr.port());

    // After the user removes the stale entry, the host is unknown again.
    assert_eq!(kh.forget("127.0.0.1", addr.port()).unwrap(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn strict_policy_refuses_unknown_hosts() {
    let addr = start_server("host_ed25519").await;
    let dir = tempfile::tempdir().unwrap();
    let kh = KnownHosts::new(dir.path().join("kh"), vec![]);
    let mut sess = connect(
        vec![config(addr, AuthMethod::Password)],
        &kh,
        HostKeyPolicy::Strict,
    );
    let prompts = drive(&mut sess, trust_and_password, |_| false).await;
    assert!(prompts.is_empty());
    assert!(
        matches!(&sess.state, ConnState::Closed { error: Some(e) } if e.contains("strict")),
        "{:?}",
        sess.state
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn encrypted_private_key_asks_for_passphrase() {
    let addr = start_server("host_ed25519").await;
    let dir = tempfile::tempdir().unwrap();
    let kh = KnownHosts::new(dir.path().join("kh"), vec![]);
    let mut cfg = config(addr, AuthMethod::PublicKey);
    cfg.private_key_path = Some(fixture("client_enc_ed25519"));
    let mut sess = connect(vec![cfg], &kh, HostKeyPolicy::Ask);
    let prompts = drive(
        &mut sess,
        |k| match k {
            PromptKind::HostKey { .. } => PromptAnswer::TrustOnce,
            PromptKind::Secret { title, .. } if title.contains("passphrase") => secret("testpass"),
            _ => PromptAnswer::Cancel,
        },
        shows("WELCOME"),
    )
    .await;
    assert_eq!(sess.state, ConnState::Connected, "prompts: {prompts:?}");
    sess.disconnect();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn keyboard_interactive_login() {
    let addr = start_server("host_ed25519").await;
    let dir = tempfile::tempdir().unwrap();
    let kh = KnownHosts::new(dir.path().join("kh"), vec![]);
    let mut sess = connect(
        vec![config(addr, AuthMethod::KeyboardInteractive)],
        &kh,
        HostKeyPolicy::Ask,
    );
    let prompts = drive(
        &mut sess,
        |k| match k {
            PromptKind::HostKey { .. } => PromptAnswer::TrustOnce,
            PromptKind::KeyboardInteractive { prompts, .. } => {
                assert_eq!(prompts, &vec![("Code: ".to_string(), false)]);
                secret("424242")
            }
            _ => PromptAnswer::Cancel,
        },
        shows("WELCOME"),
    )
    .await;
    assert_eq!(sess.state, ConnState::Connected, "prompts: {prompts:?}");
    sess.disconnect();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connection_through_jump_host() {
    let addr = start_server("host_ed25519").await;
    let dir = tempfile::tempdir().unwrap();
    let kh = KnownHosts::new(dir.path().join("kh"), vec![]);
    let jump = config(addr, AuthMethod::Password);
    let mut target = config(addr, AuthMethod::PublicKey);
    target.private_key_path = Some(fixture("client_ed25519"));
    let mut sess = connect(vec![jump, target], &kh, HostKeyPolicy::Ask);
    let prompts = drive(&mut sess, trust_and_password, shows("WELCOME")).await;
    assert_eq!(sess.state, ConnState::Connected, "prompts: {prompts:?}");
    // The same host key serves both hops: asked once, then trusted.
    let host_prompts = prompts
        .iter()
        .filter(|p| matches!(p, PromptKind::HostKey { .. }))
        .count();
    assert_eq!(host_prompts, 1);
    sess.disconnect();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_a_prompt_aborts_cleanly() {
    let addr = start_server("host_ed25519").await;
    let dir = tempfile::tempdir().unwrap();
    let kh = KnownHosts::new(dir.path().join("kh"), vec![]);
    let mut sess = connect(
        vec![config(addr, AuthMethod::Password)],
        &kh,
        HostKeyPolicy::Ask,
    );
    drive(
        &mut sess,
        |k| match k {
            PromptKind::HostKey { .. } => PromptAnswer::TrustOnce,
            _ => PromptAnswer::Cancel,
        },
        |_| false,
    )
    .await;
    assert!(
        matches!(&sess.state, ConnState::Closed { error: Some(e) } if e.contains("cancelled")),
        "{:?}",
        sess.state
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unreachable_host_reports_error() {
    // Bind and drop to get a port nothing listens on.
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let dir = tempfile::tempdir().unwrap();
    let kh = KnownHosts::new(dir.path().join("kh"), vec![]);
    let mut cfg = config(
        SocketAddr::from(([127, 0, 0, 1], port)),
        AuthMethod::Password,
    );
    cfg.connect_timeout_secs = 3;
    let mut sess = connect(vec![cfg], &kh, HostKeyPolicy::Ask);
    drive(&mut sess, trust_and_password, |_| false).await;
    assert!(
        matches!(&sess.state, ConnState::Closed { error: Some(e) } if e.contains("could not reach")),
        "{:?}",
        sess.state
    );
}

// ----- SFTP -----------------------------------------------------------------------

use rustermx::sftp;
use rustermx::sftp::transfer::{self, Direction, JobSpec, JobState, TransferQueue};
use rustermx::sftp::Remote;

/// Connects an SFTP-only session (no shell) to a server serving `root`.
async fn sftp_connect(root: &std::path::Path) -> (TerminalSession, Remote) {
    let addr = serve("host_ed25519", Some(root.to_path_buf())).await;
    let dir = tempfile::tempdir().unwrap();
    let kh = KnownHosts::new(dir.path().join("known_hosts"), vec![]);
    let mut sess = TerminalSession::new(None, 100);
    let events = sess.begin_connection();
    let mut cfg = config(addr, AuthMethod::Password);
    cfg.protocol = Protocol::Sftp;
    let params = SshParams {
        chain: vec![cfg],
        known_hosts: kh,
        policy: HostKeyPolicy::Ask,
        size: GridSize::DEFAULT,
        secrets: sess.secrets.clone(),
        shell: false,
        open_sftp: true,
        resume: None,
        log: sess.log.clone(),
    };
    let tx = client::spawn(
        &tokio::runtime::Handle::current(),
        params,
        sess.term.clone(),
        events,
    );
    sess.attach_ssh(tx);
    drive(&mut sess, trust_and_password, |s| s.sftp.is_some()).await;
    assert_eq!(sess.state, ConnState::Connected, "{:?}", sess.sftp_error);
    let sftp = sess.sftp.clone().expect("SFTP session");
    (sess, sftp)
}

/// Bytes that differ along the file, so misplaced chunks are caught.
fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| (i % 251) as u8 ^ seed).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sftp_browse_and_file_operations() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("hello.txt"), b"hi").unwrap();
    std::fs::write(root.path().join(".hidden"), b"").unwrap();
    std::fs::create_dir(root.path().join("docs")).unwrap();
    let (mut sess, s) = sftp_connect(root.path()).await;

    assert_eq!(sftp::remote_canonical(&s, "").await.unwrap(), "/");
    assert_eq!(sftp::remote_canonical(&s, "docs/..").await.unwrap(), "/");
    let list = sftp::list_remote(&s, "/").await.unwrap();
    let names: HashSet<&str> = list.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, HashSet::from(["hello.txt", ".hidden", "docs"]));
    let hello = list.iter().find(|e| e.name == "hello.txt").unwrap();
    assert!(!hello.is_dir && hello.size == 2 && hello.mtime.is_some());
    assert!(list
        .iter()
        .find(|e| e.name == ".hidden")
        .unwrap()
        .is_hidden());
    assert!(list.iter().find(|e| e.name == "docs").unwrap().is_dir);

    // mkdir, rename, chmod.
    sftp::remote_mkdir(&s, "/docs/new").await.unwrap();
    sftp::remote_rename(&s, "/hello.txt", "/docs/new/hello.txt")
        .await
        .unwrap();
    assert!(root.path().join("docs/new/hello.txt").is_file());
    sftp::remote_chmod(&s, "/docs/new/hello.txt", 0o600)
        .await
        .unwrap();
    let inner = sftp::list_remote(&s, "/docs/new").await.unwrap();
    assert_eq!(inner[0].perms.map(|p| p & 0o777), Some(0o600));
    assert_eq!(sftp::perms_string(0o600), "rw-------");

    // Recursive delete of a folder with contents.
    std::fs::write(root.path().join("docs/new/more.bin"), b"x").unwrap();
    sftp::remote_remove(&s, "/docs").await.unwrap();
    assert!(!root.path().join("docs").exists());

    // Errors come back as errors, not panics.
    assert!(sftp::list_remote(&s, "/missing").await.is_err());
    sess.disconnect();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sftp_recursive_upload_and_download() {
    let root = tempfile::tempdir().unwrap();
    let (mut sess, s) = sftp_connect(root.path()).await;

    // A local tree: nested folders, an empty folder, an empty file, and a
    // file of several chunks.
    let local = tempfile::tempdir().unwrap();
    let src = local.path().join("project");
    std::fs::create_dir_all(src.join("src/deep")).unwrap();
    std::fs::create_dir_all(src.join("empty")).unwrap();
    let big = pattern(1_300_000, 7);
    std::fs::write(src.join("src/deep/big.bin"), &big).unwrap();
    std::fs::write(src.join("README.md"), b"# demo\n").unwrap();
    std::fs::write(src.join("src/zero.txt"), b"").unwrap();

    let up = JobSpec::new(Direction::Upload, src.clone(), "/project".into());
    transfer::run(&s, &up).await.unwrap();
    assert_eq!(
        std::fs::read(root.path().join("project/src/deep/big.bin")).unwrap(),
        big
    );
    assert!(root.path().join("project/empty").is_dir());
    assert_eq!(
        std::fs::read(root.path().join("project/README.md")).unwrap(),
        b"# demo\n"
    );
    let p = &up.progress;
    use std::sync::atomic::Ordering::Relaxed;
    assert_eq!(p.files_total.load(Relaxed), 3);
    assert_eq!(p.files_done.load(Relaxed), 3);
    assert_eq!(p.done.load(Relaxed), p.total.load(Relaxed));
    assert_eq!(p.total.load(Relaxed), big.len() as u64 + 7);

    // Download it back somewhere else.
    let dst = local.path().join("copy");
    let down = JobSpec::new(Direction::Download, dst.clone(), "/project".into());
    transfer::run(&s, &down).await.unwrap();
    assert_eq!(std::fs::read(dst.join("src/deep/big.bin")).unwrap(), big);
    assert_eq!(std::fs::read(dst.join("src/zero.txt")).unwrap(), b"");
    assert!(dst.join("empty").is_dir());

    // Single-file download, replacing an existing file.
    let one = local.path().join("one.md");
    std::fs::write(&one, b"old contents that are longer").unwrap();
    let job = JobSpec::new(
        Direction::Download,
        one.clone(),
        "/project/README.md".into(),
    );
    transfer::run(&s, &job).await.unwrap();
    assert_eq!(std::fs::read(&one).unwrap(), b"# demo\n");
    sess.disconnect();
}

/// Names in a listing must not lead a download out of its folder.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_cannot_place_files_elsewhere() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("a/b");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(root.path().join("evil.txt"), "evil").unwrap();
    std::fs::write(folder.join("good.txt"), "good").unwrap();
    std::fs::write(folder.join("NAMES"), "../../evil.txt\n/evil.txt\n..\n").unwrap();
    let (mut sess, s) = sftp_connect(root.path()).await;
    let names: Vec<String> = rustermx::sftp::list_remote(&s, "/a/b")
        .await
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert!(names.iter().all(|n| !n.contains("evil")), "{names:?}");

    let local = tempfile::tempdir().unwrap();
    let to = local.path().join("x/y/b");
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    let job = JobSpec::new(Direction::Download, to.clone(), "/a/b".into());
    transfer::run(&s, &job).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(to.join("good.txt")).unwrap(),
        "good"
    );
    assert!(!local.path().join("x/evil.txt").exists());

    // Only a separator on Windows; elsewhere part of a name.
    if cfg!(windows) {
        std::fs::write(folder.join("NAMES"), "..\\..\\evil.txt\n").unwrap();
        let to = local.path().join("x/y/c");
        let job = JobSpec::new(Direction::Download, to.clone(), "/a/b".into());
        let e = transfer::run(&s, &job).await.unwrap_err();
        assert!(format!("{e:#}").contains("cannot be used"), "{e:#}");
        assert!(!to.exists() && !local.path().join("x/evil.txt").exists());
    }
    sess.disconnect();
}

/// Someone in between who has another kind of key does not pass as a new host.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_kind_of_host_key_is_pointed_out() {
    let addr = start_server("host_ed25519").await;
    let dir = tempfile::tempdir().unwrap();
    let kh = KnownHosts::new(dir.path().join("known_hosts"), vec![]);
    const OTHER: &str = "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBHpa6+qwAgy+mMqjfxeZJ/QONksLvjnC1qYgLOxJRkBl6BigKEA6CGfkwO5W7ScH3i+cD69pFhkETndtVbQfws8=";
    let other = russh::keys::PublicKey::from_openssh(OTHER).unwrap();
    kh.trust("127.0.0.1", addr.port(), &other).unwrap();
    let mut sess = connect(
        vec![config(addr, AuthMethod::Password)],
        &kh,
        HostKeyPolicy::Ask,
    );
    let prompts = drive(&mut sess, |_| PromptAnswer::Cancel, |_| false).await;
    assert!(matches!(
        prompts[..],
        [PromptKind::HostKey {
            other_known: true,
            ..
        }]
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sftp_cancel_leaves_no_partial_file() {
    let root = tempfile::tempdir().unwrap();
    let (mut sess, s) = sftp_connect(root.path()).await;
    let local = tempfile::tempdir().unwrap();
    let file = local.path().join("big.bin");
    std::fs::write(&file, pattern(2_000_000, 3)).unwrap();

    let job = JobSpec::new(Direction::Upload, file, "/big.bin".into());
    job.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    let err = transfer::run(&s, &job).await.unwrap_err();
    assert!(format!("{err:#}").contains("cancelled"));
    assert!(!root.path().join("big.bin").exists());
    sess.disconnect();
}

/// Waits until every job of the queue has finished.
async fn settle(q: &mut TransferQueue, sftp: &Option<Remote>) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        q.pump(2, &tokio::runtime::Handle::current(), |_| sftp.clone());
        q.poll();
        if q.jobs.iter().all(|j| !j.state.is_active()) {
            return;
        }
        assert!(Instant::now() < deadline, "transfers did not finish");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn transfer_queue_runs_limits_cancels_and_retries() {
    let root = tempfile::tempdir().unwrap();
    let local = tempfile::tempdir().unwrap();
    for i in 0..5 {
        std::fs::write(local.path().join(format!("f{i}.bin")), pattern(200_000, i)).unwrap();
    }
    let mut q = TransferQueue::new(None);
    let add = |q: &mut TransferQueue, i: u8| {
        q.add(
            1,
            Direction::Upload,
            local.path().join(format!("f{i}.bin")),
            format!("/f{i}.bin"),
            false,
        )
    };

    // Without a connection, jobs fail instead of hanging.
    let failed = add(&mut q, 0);
    settle(&mut q, &None).await;
    assert!(matches!(&q.jobs[0].state, JobState::Failed(e) if e.contains("not connected")));

    let (mut sess, s) = sftp_connect(root.path()).await;
    let sftp = Some(s);
    // Retry after connecting succeeds.
    q.retry(failed);
    for i in 1..5 {
        add(&mut q, i);
    }
    // A queued job cancelled before it starts never runs.
    let cancelled = q.jobs.back().unwrap().id;
    q.cancel(cancelled);
    q.pump(2, &tokio::runtime::Handle::current(), |_| sftp.clone());
    assert!(q.running() <= 2, "the concurrency limit is respected");
    settle(&mut q, &sftp).await;

    for job in &q.jobs {
        if job.id == cancelled {
            assert_eq!(job.state, JobState::Cancelled);
        } else {
            assert_eq!(job.state, JobState::Done, "{}", job.name());
        }
    }
    for i in 0..4u8 {
        assert_eq!(
            std::fs::read(root.path().join(format!("f{i}.bin"))).unwrap(),
            pattern(200_000, i)
        );
    }
    assert!(!root.path().join("f4.bin").exists());
    assert_eq!(q.active_counts(), (0, 0));
    q.clear_finished();
    assert!(q.jobs.is_empty());
    sess.disconnect();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_log_records_plain_output() {
    use rustermx::terminal::logging::LogFile;
    let addr = start_server("host_ed25519").await;
    let dir = tempfile::tempdir().unwrap();
    let kh = KnownHosts::new(dir.path().join("known_hosts"), vec![]);
    let mut sess = connect(
        vec![config(addr, AuthMethod::Password)],
        &kh,
        HostKeyPolicy::Ask,
    );
    drive(&mut sess, trust_and_password, shows("WELCOME")).await;
    assert!(sess.can_log() && !sess.logging());

    let path = dir.path().join("session.log");
    *sess.log.lock().unwrap() = Some(LogFile::open(&path, "tester@test").unwrap());
    assert!(sess.logging());
    sess.write(b"logged line\r".to_vec());
    drive(&mut sess, |_| PromptAnswer::Cancel, shows("logged line")).await;
    sess.stop_log();
    assert!(!sess.logging());
    // Output after the log stopped is not recorded.
    sess.write(b"not logged\r".to_vec());
    drive(&mut sess, |_| PromptAnswer::Cancel, shows("not logged")).await;

    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("--- RustermX session log: tester@test"));
    assert!(text.contains("logged line"), "{text}");
    assert!(!text.contains("not logged"));
    assert!(!text.contains('\x1b') && !text.contains('\r'));
    sess.disconnect();
}

// ----- port forwarding ----------------------------------------------------------

use rustermx::core::forward::{ForwardKind, PortForward};
use rustermx::ssh::forward::ForwardState;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// A free port of this computer.
fn free_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

/// Sends back what it gets, and `bye` once the other side is done.
async fn echo_service() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut c, _)) = l.accept().await {
            tokio::spawn(async move {
                let (mut r, mut w) = c.split();
                let _ = tokio::io::copy(&mut r, &mut w).await;
                let _ = w.write_all(b"bye").await;
                let _ = w.shutdown().await;
            });
        }
    });
    port
}

fn rule(kind: ForwardKind, listen_port: u16, port: u16) -> PortForward {
    PortForward {
        kind,
        listen_port,
        port,
        ..Default::default()
    }
}

async fn session_with(forwards: Vec<PortForward>) -> (TerminalSession, tempfile::TempDir) {
    let addr = start_server("host_ed25519").await;
    let dir = tempfile::tempdir().unwrap();
    let kh = KnownHosts::new(dir.path().join("known_hosts"), Vec::new());
    let mut cfg = config(addr, AuthMethod::Password);
    cfg.forwards = forwards.clone();
    let mut sess = connect(vec![cfg], &kh, HostKeyPolicy::Ask);
    sess.set_forwards(&forwards);
    drive(&mut sess, trust_and_password, |s| {
        shows("WELCOME")(s) && s.forwards.iter().all(|(_, s)| *s != ForwardState::Starting)
    })
    .await;
    (sess, dir)
}

/// Sends `data`, ends the sending side and returns everything that came back.
async fn round_trip(mut c: TcpStream, data: &[u8]) -> Vec<u8> {
    let (mut r, mut w) = c.split();
    let mut got = Vec::new();
    let send = async {
        w.write_all(data).await.unwrap();
        w.shutdown().await.unwrap();
    };
    let both = async { tokio::join!(send, r.read_to_end(&mut got)) };
    tokio::time::timeout(Duration::from_secs(15), both)
        .await
        .expect("the forwarded connection did not finish")
        .1
        .unwrap();
    got
}

#[tokio::test(flavor = "multi_thread")]
async fn local_remote_and_socks_forwarding_carry_data_both_ways() {
    let service = echo_service().await;
    let (local, remote, socks) = (free_port(), free_port(), free_port());
    let (sess, _dir) = session_with(vec![
        rule(ForwardKind::Local, local, service),
        rule(ForwardKind::Remote, remote, service),
        rule(ForwardKind::Dynamic, socks, 0),
    ])
    .await;
    assert!(
        sess.forwards
            .iter()
            .all(|(_, s)| *s == ForwardState::Active),
        "{:?}",
        sess.forwards
    );
    let data: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
    let mut want = data.clone();
    want.extend(b"bye");
    for port in [local, remote] {
        let c = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        assert!(round_trip(c, &data).await == want, "port {port}");
    }
    let mut c = TcpStream::connect(("127.0.0.1", socks)).await.unwrap();
    c.write_all(&[5, 1, 0]).await.unwrap();
    let mut hello = [0; 2];
    c.read_exact(&mut hello).await.unwrap();
    assert_eq!(hello, [5, 0]);
    let mut req = vec![5, 1, 0, 3, 9];
    req.extend(b"localhost");
    req.extend(service.to_be_bytes());
    c.write_all(&req).await.unwrap();
    let mut answer = [0; 10];
    c.read_exact(&mut answer).await.unwrap();
    assert_eq!(answer[..2], [5, 0]);
    assert!(round_trip(c, b"through socks").await == b"through socksbye");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_port_in_use_is_reported_and_the_shell_works() {
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    let (mut sess, _dir) = session_with(vec![
        rule(ForwardKind::Local, port, 1),
        rule(ForwardKind::Remote, port, 1),
    ])
    .await;
    for (_, s) in &sess.forwards {
        assert!(matches!(s, ForwardState::Failed(_)), "{s:?}");
    }
    sess.write(&b"still here"[..]);
    drive(&mut sess, trust_and_password, shows("still here")).await;
    assert_eq!(sess.state, ConnState::Connected);
}

#[tokio::test(flavor = "multi_thread")]
async fn rules_can_change_while_connected() {
    let service = echo_service().await;
    let (first, second) = (free_port(), free_port());
    for kind in [ForwardKind::Local, ForwardKind::Remote] {
        let (mut sess, _dir) = session_with(vec![rule(kind, first, service)]).await;
        sess.set_forwards(&[rule(kind, second, service)]);
        assert_eq!(sess.forwards[0].1, ForwardState::Starting);
        drive(&mut sess, trust_and_password, |s| {
            s.forwards[0].1 == ForwardState::Active
        })
        .await;
        assert!(TcpStream::connect(("127.0.0.1", first)).await.is_err());
        let c = TcpStream::connect(("127.0.0.1", second)).await.unwrap();
        assert!(round_trip(c, b"x").await == b"xbye");
        // Everything closes with the session.
        sess.disconnect();
        let closed = async {
            while TcpStream::connect(("127.0.0.1", second)).await.is_ok() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        if kind == ForwardKind::Local {
            tokio::time::timeout(Duration::from_secs(5), closed)
                .await
                .expect("the port stayed open");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_that_does_not_read_does_not_freeze_the_shell() {
    // Sends 12 MB at once, more than the queue of a channel holds.
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let service = l.local_addr().unwrap().port();
    let sent = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let done = sent.clone();
    tokio::spawn(async move {
        let (mut c, _) = l.accept().await.unwrap();
        c.write_all(&vec![7u8; 12 << 20]).await.unwrap();
        done.store(true, std::sync::atomic::Ordering::SeqCst);
        c.shutdown().await.unwrap();
    });
    let port = free_port();
    let (mut sess, _dir) = session_with(vec![rule(ForwardKind::Local, port, service)]).await;
    let mut c = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(700)).await;
    let start = Instant::now();
    sess.write(&b"responsive"[..]);
    drive(&mut sess, trust_and_password, shows("responsive")).await;
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "{:?}",
        start.elapsed()
    );
    // Nothing is lost for the slow program.
    let mut got = Vec::new();
    tokio::time::timeout(Duration::from_secs(15), c.read_to_end(&mut got))
        .await
        .expect("the data did not arrive")
        .unwrap();
    assert_eq!(got.len(), 12 << 20);
    assert!(sent.load(std::sync::atomic::Ordering::SeqCst));
}

// ----- key login ----------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn a_key_is_added_without_touching_the_others() {
    use rustermx::ssh::keys;
    let root = tempfile::tempdir().unwrap();
    let addr = serve("host_ed25519", Some(root.path().to_path_buf())).await;
    let dir = tempfile::tempdir().unwrap();
    let kh = KnownHosts::new(dir.path().join("known_hosts"), Vec::new());
    let mut sess = connect(
        vec![config(addr, AuthMethod::Password)],
        &kh,
        HostKeyPolicy::Ask,
    );
    drive(&mut sess, trust_and_password, shows("WELCOME")).await;
    sess.request_sftp();
    drive(&mut sess, trust_and_password, |s| s.sftp.is_some()).await;
    let Some(rustermx::sftp::Remote::Sftp(sftp)) = sess.sftp.clone() else {
        panic!("no sftp: {:?}", sess.sftp_error);
    };
    let a = keys::create(&dir.path().join("a"), "first", "").unwrap();
    let b = keys::create(&dir.path().join("b"), "second", "").unwrap();
    let file = root.path().join(".ssh").join("authorized_keys");

    // The folder and the file are created.
    let done = keys::install(&sftp, &a.public).await.unwrap();
    assert!(done.added && done.loose.is_none(), "{done:?}");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        format!("{}\n", a.public)
    );
    // A second time changes nothing.
    assert!(!keys::install(&sftp, &a.public).await.unwrap().added);
    // A file without a line end at its end keeps its last line.
    let old = format!("# mine\n{}", a.public);
    std::fs::write(&file, &old).unwrap();
    assert!(keys::install(&sftp, &b.public).await.unwrap().added);
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        format!("{old}\n{}\n", b.public)
    );
    assert!(keys::install(&sftp, "not a key").await.is_err());
}

// ----- transfers over a connection that breaks ------------------------------------

/// An SSH server on a runtime of its own, so it can be shut down with all
/// its connections, as if the network was cut.
struct Breakable {
    rt: Option<tokio::runtime::Runtime>,
    addr: SocketAddr,
}

impl Breakable {
    async fn start(root: &std::path::Path) -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let root = root.to_path_buf();
        let addr = rt
            .spawn(async move { serve("host_ed25519", Some(root)).await })
            .await
            .unwrap();
        Self { rt: Some(rt), addr }
    }

    fn cut(&mut self) {
        if let Some(rt) = self.rt.take() {
            rt.shutdown_background();
        }
    }

    async fn connect(&self) -> (TerminalSession, Remote) {
        let dir = tempfile::tempdir().unwrap();
        let kh = KnownHosts::new(dir.path().join("known_hosts"), vec![]);
        let mut sess = connect(
            vec![config(self.addr, AuthMethod::Password)],
            &kh,
            HostKeyPolicy::Ask,
        );
        drive(&mut sess, trust_and_password, shows("WELCOME")).await;
        sess.request_sftp();
        drive(&mut sess, trust_and_password, |s| s.sftp.is_some()).await;
        let sftp = sess.sftp.clone().unwrap();
        (sess, sftp)
    }
}

impl Drop for Breakable {
    fn drop(&mut self) {
        self.cut();
    }
}

const BIG: usize = 48 << 20;

/// Lets the queue run until the first job has moved `bytes`, then cuts the
/// connection and waits for the job to notice.
async fn run_until_cut(q: &mut TransferQueue, sftp: Remote, server: &mut Breakable, bytes: u64) {
    use std::sync::atomic::Ordering::Relaxed;
    let rt = tokio::runtime::Handle::current();
    q.pump(2, &rt, |_| Some(sftp.clone()));
    let deadline = Instant::now() + Duration::from_secs(40);
    while q.jobs[0].progress.done.load(Relaxed) < bytes {
        assert!(Instant::now() < deadline, "no progress");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    server.cut();
    while q.jobs[0].state == JobState::Running {
        assert!(Instant::now() < deadline, "the job did not stop");
        assert!(q.poll().is_empty(), "{:?}", q.jobs[0].state);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(q.jobs[0].state, JobState::Waiting);
}

#[tokio::test(flavor = "multi_thread")]
async fn interrupted_transfers_go_on_where_they_stopped() {
    use std::sync::atomic::Ordering::Relaxed;
    for direction in [Direction::Upload, Direction::Download] {
        let (remote, local) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (from, to) = match direction {
            Direction::Upload => (local.path(), remote.path()),
            Direction::Download => (remote.path(), local.path()),
        };
        // A folder: "a" is complete when the big file breaks off.
        std::fs::create_dir(from.join("d")).unwrap();
        std::fs::write(from.join("d/a"), b"small").unwrap();
        let data = pattern(BIG, 9);
        std::fs::write(from.join("d/big"), &data).unwrap();
        std::fs::write(from.join("d/c"), b"last").unwrap();

        let mut server = Breakable::start(remote.path()).await;
        let (_sess, sftp) = server.connect().await;
        let mut q = TransferQueue::new(None);
        q.add(1, direction, local.path().join("d"), "/d".into(), true);
        run_until_cut(&mut q, sftp, &mut server, 4 << 20).await;
        let kept = std::fs::metadata(to.join("d/big")).unwrap().len();
        assert!(kept > 0 && kept < BIG as u64, "{kept}");

        // While the tab reconnects, the job waits.
        let rt = tokio::runtime::Handle::current();
        q.pump(2, &rt, |_| transfer::Access::Soon);
        assert_eq!(q.jobs[0].state, JobState::Waiting);

        let server = Breakable::start(remote.path()).await;
        let (_sess, sftp) = server.connect().await;
        settle(&mut q, &Some(sftp)).await;
        assert_eq!(q.jobs[0].state, JobState::Done);
        assert!(std::fs::read(to.join("d/big")).unwrap() == data);
        assert_eq!(std::fs::read(to.join("d/a")).unwrap(), b"small");
        assert_eq!(std::fs::read(to.join("d/c")).unwrap(), b"last");
        let p = &q.jobs[0].progress;
        assert!(
            p.skipped.load(Relaxed) > 1 << 20,
            "{direction:?} started again"
        );
        assert_eq!(p.done.load(Relaxed), p.total.load(Relaxed));
        assert_eq!(p.files_done.load(Relaxed), 3);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_source_is_sent_from_the_start() {
    use std::sync::atomic::Ordering::Relaxed;
    let (remote, local) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let file = local.path().join("big");
    std::fs::write(&file, pattern(BIG, 1)).unwrap();
    let mut server = Breakable::start(remote.path()).await;
    let (_sess, sftp) = server.connect().await;
    let mut q = TransferQueue::new(None);
    q.add(1, Direction::Upload, file.clone(), "/big".into(), false);
    run_until_cut(&mut q, sftp, &mut server, 4 << 20).await;
    let new = pattern(3_000_000, 77);
    std::fs::write(&file, &new).unwrap();
    let server = Breakable::start(remote.path()).await;
    let (_sess, sftp) = server.connect().await;
    settle(&mut q, &Some(sftp)).await;
    assert_eq!(q.jobs[0].state, JobState::Done);
    assert_eq!(q.jobs[0].progress.skipped.load(Relaxed), 0);
    assert!(std::fs::read(remote.path().join("big")).unwrap() == new);
}

#[tokio::test(flavor = "multi_thread")]
async fn giving_up_a_waiting_transfer_removes_the_part() {
    for direction in [Direction::Upload, Direction::Download] {
        let (remote, local) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (from, to) = match direction {
            Direction::Upload => (local.path(), remote.path()),
            Direction::Download => (remote.path(), local.path()),
        };
        std::fs::write(from.join("big"), pattern(BIG, 2)).unwrap();
        let mut server = Breakable::start(remote.path()).await;
        let (_sess, sftp) = server.connect().await;
        let mut q = TransferQueue::new(None);
        q.add(1, direction, local.path().join("big"), "/big".into(), false);
        run_until_cut(&mut q, sftp, &mut server, 4 << 20).await;
        // The tab was disconnected for good: failed, but Retry continues.
        let rt = tokio::runtime::Handle::current();
        q.pump(2, &rt, |_| None);
        assert_eq!(q.poll().len(), 1);
        assert!(q.jobs[0].can_continue());
        assert!(to.join("big").exists());
        q.clear_finished();
        assert!(q.jobs.is_empty());
        let server = Breakable::start(remote.path()).await;
        let (_sess, sftp) = server.connect().await;
        q.pump(2, &rt, |_| Some(sftp.clone()));
        let deadline = Instant::now() + Duration::from_secs(5);
        while to.join("big").exists() {
            assert!(
                Instant::now() < deadline,
                "{direction:?}: the part was left"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(from.join("big").exists());
    }
}

// ----- editing files of the server ------------------------------------------------

use rustermx::sftp::edit::{EditEvent, EditState, Edits};

/// Polls until something is reported.
async fn next_event(edits: &mut Edits, sftp: &Option<Remote>) -> EditEvent {
    let deadline = Instant::now() + Duration::from_secs(20);
    let rt = tokio::runtime::Handle::current();
    loop {
        if let Some(e) = edits.poll(&rt, |_| sftp.clone().into()).pop() {
            return e;
        }
        assert!(Instant::now() < deadline, "{:?}", edits.items[0].state);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_saved_file_goes_back_to_the_server() {
    let (root, copies) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let conf = root.path().join("app.conf");
    std::fs::write(&conf, "port = 1\n").unwrap();
    let (_sess, sftp) = sftp_connect(root.path()).await;
    let access = Some(sftp.clone());
    let rt = tokio::runtime::Handle::current();
    let mut edits = Edits::new(copies.path().join("edits"), None);
    assert!(edits.open(1, "/app.conf", &sftp, &rt).is_none());
    let EditEvent::Open(local) = next_event(&mut edits, &access).await else {
        panic!("not opened");
    };
    assert_eq!(std::fs::read_to_string(&local).unwrap(), "port = 1\n");
    // Asking again opens the same copy.
    assert_eq!(
        edits.open(1, "/app.conf", &sftp, &rt),
        Some(EditEvent::Open(local.clone()))
    );
    let uploaded = EditEvent::Uploaded {
        tab_id: 1,
        name: "app.conf".into(),
    };
    for text in ["port = 2\n", "port = 3 and longer\n", "3\n"] {
        std::fs::write(&local, text).unwrap();
        assert_eq!(next_event(&mut edits, &access).await, uploaded);
        assert_eq!(std::fs::read_to_string(&conf).unwrap(), text);
    }

    // Someone else changes it: nothing is overwritten without asking.
    std::fs::write(&conf, "changed by someone else\n").unwrap();
    std::fs::write(&local, "mine\n").unwrap();
    assert!(matches!(
        next_event(&mut edits, &access).await,
        EditEvent::Conflict { .. }
    ));
    let theirs = std::fs::read_to_string(&conf).unwrap();
    assert_eq!(theirs, "changed by someone else\n");
    assert!(edits.items[0].is_unsent());
    edits.overwrite(edits.items[0].id);
    assert_eq!(next_event(&mut edits, &access).await, uploaded);
    assert_eq!(std::fs::read_to_string(&conf).unwrap(), "mine\n");

    // Without a connection the change waits; giving up keeps the copy.
    std::fs::write(&local, "offline\n").unwrap();
    for _ in 0..80 {
        assert!(edits.poll(&rt, |_| None.into()).is_empty());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(edits.items[0].state, EditState::Synced);
    assert!(edits.items[0].is_unsent());
    assert_eq!(edits.stop(edits.items[0].id), Some(local.clone()));
    assert_eq!(std::fs::read_to_string(&local).unwrap(), "offline\n");
    assert!(edits.left_behind().is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn copies_the_server_has_are_deleted() {
    let (root, copies) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::write(root.path().join("a"), "x").unwrap();
    let (_sess, sftp) = sftp_connect(root.path()).await;
    let access = Some(sftp.clone());
    let rt = tokio::runtime::Handle::current();
    let mut edits = Edits::new(copies.path().join("edits"), None);
    edits.open(1, "/a", &sftp, &rt);
    assert!(matches!(
        next_event(&mut edits, &access).await,
        EditEvent::Open(_)
    ));
    assert_eq!(edits.stop(edits.items[0].id), None);
    assert!(edits.left_behind().is_none());
    edits.open(1, "/missing", &sftp, &rt);
    assert!(matches!(
        next_event(&mut edits, &access).await,
        EditEvent::Failed { .. }
    ));
    assert!(edits.items.is_empty());
}

// ----- a real OpenSSH server ----------------------------------------------------

/// A TCP connection to `port` that can be cut.
async fn cuttable(port: u16) -> Breakable {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let addr = l.local_addr().unwrap();
    rt.spawn(async move {
        let l = TcpListener::from_std(l).unwrap();
        while let Ok((mut a, _)) = l.accept().await {
            tokio::spawn(async move {
                let mut b = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut a, &mut b).await;
            });
        }
    });
    Breakable { rt: Some(rt), addr }
}

/// Everything that matters, against sshd on this computer. Needs an account
/// made for this test, as it changes files there:
/// `RUSTERMX_SSHD=user:password cargo test --test ssh_integration -- --ignored`
/// (CI does this, see `.github/workflows/ci.yml`).
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs an OpenSSH server and RUSTERMX_SSHD"]
async fn works_with_openssh() {
    use rustermx::ssh::keys;
    use std::sync::atomic::Ordering::Relaxed;
    let account = std::env::var("RUSTERMX_SSHD").expect("RUSTERMX_SSHD=user:password");
    let (user, password) = account.split_once(':').unwrap();
    let dir = tempfile::tempdir().unwrap();
    let kh = KnownHosts::new(dir.path().join("known_hosts"), vec![]);
    let session = |port: u16, auth: AuthMethod| {
        let mut c = config(SocketAddr::from(([127, 0, 0, 1], port)), auth);
        c.username = user.into();
        c
    };
    let answer = |k: &PromptKind| match k {
        PromptKind::KeyboardInteractive { prompts, .. } => PromptAnswer::Values(
            prompts
                .iter()
                .map(|_| Zeroizing::new(password.to_string()))
                .collect(),
        ),
        PromptKind::HostKey { .. } => PromptAnswer::TrustAndSave,
        PromptKind::Secret { title, .. } if title == "Key passphrase" => secret("open sesame"),
        PromptKind::Secret { .. } => secret(password),
    };

    // Password login, a shell, port forwardings.
    let service = echo_service().await;
    let (l, r, d) = (free_port(), free_port(), free_port());
    let forwards = vec![
        rule(ForwardKind::Local, l, service),
        rule(ForwardKind::Remote, r, service),
        rule(ForwardKind::Dynamic, d, 0),
    ];
    let mut cfg = session(22, AuthMethod::Password);
    cfg.forwards = forwards.clone();
    let mut sess = connect(vec![cfg], &kh, HostKeyPolicy::Ask);
    sess.set_forwards(&forwards);
    drive(&mut sess, answer, |s| s.state == ConnState::Connected).await;
    sess.write(b"echo \"it\"\"works\"\r".to_vec());
    drive(&mut sess, answer, shows("itworks")).await;
    drive(&mut sess, answer, |s| {
        s.forwards.iter().all(|(_, s)| *s != ForwardState::Starting)
    })
    .await;
    assert!(
        sess.forwards
            .iter()
            .all(|(_, s)| *s == ForwardState::Active),
        "{:?}",
        sess.forwards
    );
    let data = pattern(3_000_000, 5);
    for port in [l, r] {
        let c = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let got = round_trip(c, &data).await;
        assert!(
            got.len() == data.len() + 3 && got.starts_with(&data),
            "{port}"
        );
    }

    // Put a key there and log in with it alone.
    sess.request_sftp();
    drive(&mut sess, answer, |s| s.sftp.is_some()).await;
    let Some(Remote::Sftp(sftp)) = sess.sftp.clone() else {
        panic!("no sftp: {:?}", sess.sftp_error);
    };
    let file = dir.path().join("key");
    let key = keys::create(&file, "test", "open sesame").unwrap();
    let readable = std::process::Command::new("ssh-keygen")
        .args(["-y", "-P", "open sesame", "-f"])
        .arg(&file)
        .output()
        .unwrap();
    let theirs = String::from_utf8_lossy(&readable.stdout);
    let both = |s: &str| s.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
    assert_eq!(both(&theirs), both(&key.public), "ssh-keygen reads the key");
    let done = keys::install(&sftp, &key.public).await.unwrap();
    assert!(done.added && done.loose.is_none(), "{done:?}");
    let mut cfg = session(22, AuthMethod::PublicKey);
    cfg.private_key_path = Some(file);
    let mut by_key = connect(vec![cfg.clone()], &kh, HostKeyPolicy::Strict);
    let seen = drive(&mut by_key, answer, |s| s.state == ConnState::Connected).await;
    assert_eq!(by_key.state, ConnState::Connected);
    assert!(
        matches!(&seen[..], [PromptKind::Secret { title, .. }] if title == "Key passphrase"),
        "{seen:?}"
    );

    // Transfers that break off and go on.
    let home = "rustermx test ü";
    let src = dir.path().join("from");
    std::fs::create_dir_all(src.join("sub folder")).unwrap();
    std::fs::write(src.join("a"), "small").unwrap();
    std::fs::write(src.join("sub folder/ä.txt"), "umlaut").unwrap();
    let big = pattern(BIG, 9);
    std::fs::write(src.join("big"), &big).unwrap();
    let back = dir.path().join("back");
    for (direction, local) in [(Direction::Upload, &src), (Direction::Download, &back)] {
        let mut q = TransferQueue::new(None);
        q.add(1, direction, local.clone(), home.into(), true);
        for last in [false, true] {
            let mut line = cuttable(22).await;
            cfg.port = line.addr.port();
            let mut s = connect(vec![cfg.clone()], &kh, HostKeyPolicy::Ask);
            drive(&mut s, answer, |s| s.state == ConnState::Connected).await;
            s.request_sftp();
            drive(&mut s, answer, |s| s.sftp.is_some()).await;
            let sftp = s.sftp.clone().unwrap();
            if last {
                settle(&mut q, &Some(sftp)).await;
            } else {
                run_until_cut(&mut q, sftp, &mut line, 4 << 20).await;
            }
        }
        assert_eq!(q.jobs[0].state, JobState::Done, "{direction:?}");
        let skipped = q.jobs[0].progress.skipped.load(Relaxed);
        assert!(skipped > 1 << 20, "{direction:?} started again");
    }
    assert!(std::fs::read(back.join("big")).unwrap() == big);
    let small = std::fs::read_to_string(back.join("sub folder/ä.txt")).unwrap();
    assert_eq!(small, "umlaut");

    // Editing a file there.
    let remote = Some(Remote::Sftp(sftp.clone()));
    let rt = tokio::runtime::Handle::current();
    let mut edits = Edits::new(dir.path().join("edits"), None);
    let path = format!("{home}/a");
    edits.open(1, &path, remote.as_ref().unwrap(), &rt);
    let EditEvent::Open(copy) = next_event(&mut edits, &remote).await else {
        panic!("not opened");
    };
    std::fs::write(&copy, "edited here").unwrap();
    assert!(matches!(
        next_event(&mut edits, &remote).await,
        EditEvent::Uploaded { .. }
    ));
    assert_eq!(sftp.read(path.as_str()).await.unwrap(), b"edited here");
}
