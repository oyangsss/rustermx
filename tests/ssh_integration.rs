//! End-to-end tests of the SSH engine against an in-process SSH server
//! (russh's server side) on 127.0.0.1. Nothing here touches the network or
//! the user's own known_hosts.

use nexterm::core::session::{AuthMethod, Protocol, SessionConfig};
use nexterm::core::settings::HostKeyPolicy;
use nexterm::ssh::client::{self, SshParams};
use nexterm::ssh::known_hosts::KnownHosts;
use nexterm::terminal::emulator::{screen_text, GridSize};
use nexterm::terminal::session::{ConnState, PromptAnswer, PromptKind, TerminalSession};
use russh::server::{self, Auth, Msg, Server as _, Session, VerifiedPublicKey};
use russh::{Channel, ChannelId, MethodKind, MethodSet};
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

use nexterm::sftp;
use nexterm::sftp::transfer::{self, Direction, JobSpec, JobState, TransferQueue};
use nexterm::sftp::Remote;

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
    use nexterm::terminal::logging::LogFile;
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
    assert!(text.starts_with("--- NexTerm session log: tester@test"));
    assert!(text.contains("logged line"), "{text}");
    assert!(!text.contains("not logged"));
    assert!(!text.contains('\x1b') && !text.contains('\r'));
    sess.disconnect();
}
