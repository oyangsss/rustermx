//! FTP and explicit FTPS against an in-process libunftp server: login,
//! browsing, file operations, recursive transfers through the queue,
//! certificate verification and the no-downgrade rule.

#[path = "support/ftp_server.rs"]
mod ftp_server;

use ftp_server::{make_certs, Options, PASSWORD, USER};
use rustermx::core::session::{Protocol, SessionConfig};
use rustermx::ftp::session::{spawn, FtpParams};
use rustermx::ftp::{connect, ConnectError, FtpClient, FtpConfig, Security};
use rustermx::sftp::transfer::{self, Direction, JobSpec, JobState, TransferQueue};
use rustermx::sftp::{self, Remote};
use rustermx::terminal::session::{ConnState, PromptAnswer, PromptKind, TerminalSession};
use rustls::pki_types::CertificateDer;
use std::net::SocketAddr;
use std::path::Path;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

fn config(addr: SocketAddr, security: Security) -> FtpConfig {
    FtpConfig {
        host: "127.0.0.1".into(),
        port: addr.port(),
        username: USER.into(),
        password: Zeroizing::new(PASSWORD.into()),
        security,
        passive: true,
        verify_tls: true,
        timeout: Duration::from_secs(10),
        extra_roots: Vec::new(),
    }
}

fn seed(root: &Path) {
    std::fs::write(root.join("readme.txt"), b"hello over ftp\n").unwrap();
    std::fs::create_dir_all(root.join("docs/nested")).unwrap();
    std::fs::write(root.join("docs/a.txt"), b"A").unwrap();
    std::fs::write(root.join("docs/nested/b.bin"), vec![7u8; 300_000]).unwrap();
}

async fn client(cfg: FtpConfig) -> Remote {
    let conn = connect(&cfg)
        .await
        .unwrap_or_else(|e| panic!("connect: {e}"));
    Remote::Ftp(FtpClient::new(cfg, conn))
}

/// Browsing and every file operation the file manager offers.
async fn exercise_browsing(remote: &Remote, root: &Path) {
    assert_eq!(sftp::remote_canonical(remote, "").await.unwrap(), "/");
    assert_eq!(
        sftp::remote_canonical(remote, "docs").await.unwrap(),
        "/docs"
    );
    let mut names: Vec<_> = sftp::list_remote(remote, "/")
        .await
        .unwrap()
        .into_iter()
        .map(|e| (e.name, e.is_dir, e.size))
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec![
            ("docs".to_string(), true, 0),
            ("readme.txt".to_string(), false, 15)
        ]
    );

    sftp::remote_mkdir(remote, "/new folder").await.unwrap();
    assert!(root.join("new folder").is_dir());
    sftp::remote_rename(remote, "/readme.txt", "/new folder/renamed.txt")
        .await
        .unwrap();
    assert!(root.join("new folder/renamed.txt").is_file());
    sftp::remote_remove(remote, "/new folder").await.unwrap();
    assert!(!root.join("new folder").exists(), "recursive delete");
    let err = sftp::remote_mkdir(remote, "/docs").await.unwrap_err();
    assert!(
        format!("{err:#}").contains("cannot create /docs"),
        "{err:#}"
    );
}

/// Recursive download and upload through the transfer queue (two at once).
async fn exercise_transfers(remote: &Remote, root: &Path) {
    let local = tempfile::tempdir().unwrap();
    let mut q = TransferQueue::new(None);
    let rt = tokio::runtime::Handle::current();
    q.add(
        1,
        Direction::Download,
        local.path().join("docs"),
        "/docs".into(),
        true,
    );
    std::fs::create_dir_all(local.path().join("up/sub")).unwrap();
    std::fs::write(local.path().join("up/sub/c.txt"), b"uploaded").unwrap();
    std::fs::write(local.path().join("up/big.bin"), vec![3u8; 1_000_000]).unwrap();
    q.add(
        1,
        Direction::Upload,
        local.path().join("up"),
        "/up".into(),
        true,
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let r = Some(remote.clone());
        q.pump(2, &rt, |_| r.clone());
        for f in q.poll() {
            assert!(f.ok, "transfer failed: {}", f.message);
        }
        if q.jobs.iter().all(|j| !j.state.is_active()) {
            break;
        }
        assert!(Instant::now() < deadline, "transfers did not finish");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(q.jobs.iter().all(|j| j.state == JobState::Done));
    assert_eq!(
        std::fs::read(local.path().join("docs/nested/b.bin")).unwrap(),
        vec![7u8; 300_000]
    );
    assert_eq!(
        std::fs::read(local.path().join("docs/a.txt")).unwrap(),
        b"A"
    );
    assert_eq!(
        std::fs::read(root.join("up/sub/c.txt")).unwrap(),
        b"uploaded"
    );
    assert_eq!(
        std::fs::read(root.join("up/big.bin")).unwrap().len(),
        1_000_000
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn plain_ftp_browse_and_transfer() {
    let root = tempfile::tempdir().unwrap();
    seed(root.path());
    let addr = ftp_server::start(
        root.path().to_path_buf(),
        Options {
            tls: None,
            require_tls: false,
        },
    )
    .await;
    let remote = client(config(addr, Security::None)).await;
    assert_eq!(remote.label(), "FTP");
    exercise_browsing(&remote, root.path()).await;
    // A missing remote file fails cleanly and leaves no empty local file.
    let local = tempfile::tempdir().unwrap();
    let target = local.path().join("missing.txt");
    let job = JobSpec::new(
        Direction::Download,
        target.clone(),
        "/nope/missing.txt".into(),
    );
    let err = transfer::run(&remote, &job).await.unwrap_err();
    assert!(format!("{err:#}").contains("missing.txt"), "{err:#}");
    assert!(!target.exists());
    exercise_transfers(&remote, root.path()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn explicit_ftps_with_verified_certificate() {
    let root = tempfile::tempdir().unwrap();
    seed(root.path());
    let certs_dir = tempfile::tempdir().unwrap();
    let certs = make_certs(certs_dir.path());
    let addr = ftp_server::start(
        root.path().to_path_buf(),
        Options {
            tls: Some(&certs),
            require_tls: true,
        },
    )
    .await;
    let mut cfg = config(addr, Security::Explicit);
    cfg.extra_roots = vec![certs.ca.clone()];
    let remote = client(cfg).await;
    assert_eq!(remote.label(), "FTPS");
    exercise_browsing(&remote, root.path()).await;
    // Data connections are encrypted too (the server requires it).
    exercise_transfers(&remote, root.path()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn untrusted_certificate_is_rejected_unless_verification_is_off() {
    let root = tempfile::tempdir().unwrap();
    let certs_dir = tempfile::tempdir().unwrap();
    let certs = make_certs(certs_dir.path());
    let addr = ftp_server::start(
        root.path().to_path_buf(),
        Options {
            tls: Some(&certs),
            require_tls: true,
        },
    )
    .await;

    // The throwaway CA is not in the system store.
    let err = connect(&config(addr, Security::Explicit))
        .await
        .err()
        .expect("an untrusted certificate must fail");
    let msg = err.to_string();
    assert!(msg.contains("certificate was rejected"), "{msg}");
    assert!(msg.contains("not signed by an authority"), "{msg}");

    // Wrong host name: trusted CA, but the certificate is for localhost /
    // 127.0.0.1 only.
    let mut cfg = config(addr, Security::Explicit);
    cfg.host = "127.0.0.2".into();
    cfg.extra_roots = vec![certs.ca.clone()];
    if let Err(e) = connect(&cfg).await {
        // 127.0.0.2 may not be routable everywhere; when it is, the name
        // check must fail.
        let m = e.to_string();
        assert!(
            m.contains("different host name") || m.contains("connect"),
            "{m}"
        );
    } else {
        panic!("a certificate for another host must not be accepted");
    }

    // Verification off: encrypted, accepted.
    let mut cfg = config(addr, Security::Explicit);
    cfg.verify_tls = false;
    let remote = client(cfg).await;
    assert!(sftp::list_remote(&remote, "/").await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn explicit_ftps_never_downgrades() {
    // A server without TLS answers AUTH TLS with an error.
    let root = tempfile::tempdir().unwrap();
    let addr = ftp_server::start(
        root.path().to_path_buf(),
        Options {
            tls: None,
            require_tls: false,
        },
    )
    .await;
    let err = connect(&config(addr, Security::Explicit))
        .await
        .err()
        .expect("explicit FTPS must not continue without TLS");
    let msg = err.to_string();
    assert!(msg.contains("does not offer explicit FTPS"), "{msg}");
    assert!(msg.contains("not continued without encryption"), "{msg}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wrong_password_and_server_requiring_tls() {
    let root = tempfile::tempdir().unwrap();
    let certs_dir = tempfile::tempdir().unwrap();
    let certs = make_certs(certs_dir.path());
    let plain = ftp_server::start(
        root.path().to_path_buf(),
        Options {
            tls: None,
            require_tls: false,
        },
    )
    .await;
    let mut cfg = config(plain, Security::None);
    cfg.password = Zeroizing::new("wrong".into());
    assert!(matches!(connect(&cfg).await, Err(ConnectError::Login(_))));

    let tls_only = ftp_server::start(
        root.path().to_path_buf(),
        Options {
            tls: Some(&certs),
            require_tls: true,
        },
    )
    .await;
    // Plain FTP to a server that insists on TLS is refused by the server.
    assert!(connect(&config(tls_only, Security::None)).await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_upload_leaves_no_partial_file() {
    let root = tempfile::tempdir().unwrap();
    let addr = ftp_server::start(
        root.path().to_path_buf(),
        Options {
            tls: None,
            require_tls: false,
        },
    )
    .await;
    let remote = client(config(addr, Security::None)).await;
    let local = tempfile::tempdir().unwrap();
    let file = local.path().join("huge.bin");
    std::fs::write(&file, vec![1u8; 32 * 1024 * 1024]).unwrap();
    let job = JobSpec::new(Direction::Upload, file, "/huge.bin".into());
    let cancel = job.cancel.clone();
    let progress = job.progress.clone();
    let task = tokio::spawn(async move { transfer::run(&remote, &job).await });
    let deadline = Instant::now() + Duration::from_secs(20);
    while progress.done.load(std::sync::atomic::Ordering::Relaxed) == 0 {
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    let r = task.await.unwrap();
    assert!(format!("{:#}", r.unwrap_err()).contains("cancelled"));
    // The server may need a moment to close the file before it is deleted.
    let deadline = Instant::now() + Duration::from_secs(5);
    while root.path().join("huge.bin").exists() {
        assert!(Instant::now() < deadline, "partial upload left behind");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The tab's connection task: asks for the password, re-asks after a wrong
/// one, then hands over an FTP client.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_task_prompts_and_connects() {
    let root = tempfile::tempdir().unwrap();
    seed(root.path());
    let certs_dir = tempfile::tempdir().unwrap();
    let certs = make_certs(certs_dir.path());
    let addr = ftp_server::start(
        root.path().to_path_buf(),
        Options {
            tls: Some(&certs),
            require_tls: true,
        },
    )
    .await;
    let mut s = SessionConfig::new("test ftps", Protocol::FtpsExplicit);
    s.host = "127.0.0.1".into();
    s.port = addr.port();
    s.username = USER.into();
    s.connect_timeout_secs = 10;

    let mut sess = TerminalSession::new(None, 100);
    let events = sess.begin_connection();
    let tx = spawn(
        &tokio::runtime::Handle::current(),
        FtpParams {
            session: s,
            secrets: sess.secrets.clone(),
            extra_roots: vec![CertificateDer::from(certs.ca.to_vec())],
        },
        events,
    );
    sess.attach_task(tx);
    sess.sftp_pending = true;

    let mut prompts = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    while sess.sftp.is_none() {
        sess.poll();
        while let Some(p) = sess.prompts.pop_front() {
            let first = prompts.is_empty();
            prompts.push(p.kind.clone());
            let pw = if first { "wrong" } else { PASSWORD };
            p.answer(PromptAnswer::Values(vec![Zeroizing::new(pw.into())]));
        }
        assert!(sess.state.is_open(), "closed: {:?}", sess.state);
        assert!(Instant::now() < deadline, "no connection: {:?}", sess.state);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    while sess.state != ConnState::Connected {
        sess.poll();
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(prompts.len(), 2);
    assert!(matches!(
        &prompts[0],
        PromptKind::Secret { retry: false, .. }
    ));
    assert!(matches!(
        &prompts[1],
        PromptKind::Secret { retry: true, .. }
    ));
    let remote = sess.sftp.clone().unwrap();
    assert!(sftp::list_remote(&remote, "/")
        .await
        .unwrap()
        .iter()
        .any(|e| e.name == "readme.txt"));

    // A reconnect in the same tab uses the remembered password: no prompt.
    let events = sess.begin_connection();
    let mut s2 = SessionConfig::new("again", Protocol::FtpsExplicit);
    s2.host = "127.0.0.1".into();
    s2.port = addr.port();
    s2.username = USER.into();
    let tx = spawn(
        &tokio::runtime::Handle::current(),
        FtpParams {
            session: s2,
            secrets: sess.secrets.clone(),
            extra_roots: vec![certs.ca.clone()],
        },
        events,
    );
    sess.attach_task(tx);
    let deadline = Instant::now() + Duration::from_secs(20);
    while sess.state != ConnState::Connected {
        sess.poll();
        assert!(sess.prompts.is_empty(), "asked again");
        assert!(sess.state.is_open(), "closed: {:?}", sess.state);
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    sess.disconnect();
    assert!(!sess.state.is_open());
}

/// Runs one FTP connection task to completion of the login, answering
/// prompts with `answer`. Returns the prompts seen and the credential
/// updates reported.
async fn connect_tab(
    s: &SessionConfig,
    store: Option<std::sync::Arc<dyn rustermx::security::SecretBackend>>,
    mut answer: impl FnMut(&PromptKind) -> PromptAnswer,
) -> (Vec<PromptKind>, Vec<rustermx::security::CredentialUpdate>) {
    let mut sess = TerminalSession::new(None, 100);
    sess.secrets.lock().unwrap().store = store;
    let events = sess.begin_connection();
    let tx = spawn(
        &tokio::runtime::Handle::current(),
        FtpParams {
            session: s.clone(),
            secrets: sess.secrets.clone(),
            extra_roots: Vec::new(),
        },
        events,
    );
    sess.attach_task(tx);
    let (mut prompts, mut updates) = (Vec::new(), Vec::new());
    let deadline = Instant::now() + Duration::from_secs(20);
    while sess.state != ConnState::Connected || sess.sftp.is_none() {
        updates.extend(sess.poll().credentials);
        while let Some(p) = sess.prompts.pop_front() {
            let a = answer(&p.kind);
            prompts.push(p.kind.clone());
            p.answer(a);
        }
        assert!(sess.state.is_open(), "closed: {:?}", sess.state);
        assert!(Instant::now() < deadline, "no connection: {:?}", sess.state);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // The save is reported right after the login.
    tokio::time::sleep(Duration::from_millis(100)).await;
    updates.extend(sess.poll().credentials);
    sess.disconnect();
    (prompts, updates)
}

/// "Remember" saves the password in the credential store; a new tab of the
/// same session then logs in without asking. A saved password that stopped
/// working is asked for again, with "Remember" already ticked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remembered_password_is_used_by_a_new_tab() {
    use rustermx::core::session::SecretKind;
    use rustermx::security::{account, MemoryBackend, SecretBackend};
    let root = tempfile::tempdir().unwrap();
    seed(root.path());
    let addr = ftp_server::start(
        root.path().to_path_buf(),
        Options {
            tls: None,
            require_tls: false,
        },
    )
    .await;
    let mut s = SessionConfig::new("saved", Protocol::Ftp);
    s.host = "127.0.0.1".into();
    s.port = addr.port();
    s.username = USER.into();
    s.connect_timeout_secs = 10;
    let backend = std::sync::Arc::new(MemoryBackend::default());
    let store: std::sync::Arc<dyn SecretBackend> = backend.clone();

    // No store: no "Remember" offered.
    let (prompts, updates) = connect_tab(&s, None, |_| {
        PromptAnswer::Values(vec![Zeroizing::new(PASSWORD.into())])
    })
    .await;
    assert!(matches!(
        &prompts[..],
        [PromptKind::Secret { remember: None, .. }]
    ));
    assert!(updates.is_empty());

    // With a store: offered unticked; the user ticks it.
    let (prompts, updates) = connect_tab(&s, Some(store.clone()), |_| PromptAnswer::Secret {
        value: Zeroizing::new(PASSWORD.into()),
        remember: true,
    })
    .await;
    assert!(matches!(
        &prompts[..],
        [PromptKind::Secret {
            remember: Some(false),
            ..
        }]
    ));
    assert_eq!(updates.len(), 1);
    assert!(updates[0].saved && updates[0].error.is_none());
    assert_eq!(updates[0].kind, SecretKind::Password);
    let acc = account(s.id, SecretKind::Password);
    assert_eq!(backend.get(&acc).unwrap().unwrap().as_str(), PASSWORD);

    // The app records it on the session; a new tab connects silently.
    s.set_secret_saved(SecretKind::Password, true);
    let (prompts, updates) = connect_tab(&s, Some(store.clone()), |k| {
        panic!("asked although saved: {k:?}")
    })
    .await;
    assert!(prompts.is_empty() && updates.is_empty());

    // The server password changed: asked again (Remember ticked), and the
    // new one replaces the saved one.
    backend.set(&acc, "outdated").unwrap();
    let (prompts, updates) = connect_tab(&s, Some(store.clone()), |_| PromptAnswer::Secret {
        value: Zeroizing::new(PASSWORD.into()),
        remember: true,
    })
    .await;
    assert!(matches!(
        &prompts[..],
        [PromptKind::Secret {
            retry: true,
            remember: Some(true),
            ..
        }]
    ));
    assert_eq!(updates.len(), 1);
    assert_eq!(backend.get(&acc).unwrap().unwrap().as_str(), PASSWORD);

    // Unticking "Remember" removes the saved password.
    backend.set(&acc, "outdated").unwrap();
    let (_, updates) = connect_tab(&s, Some(store), |_| PromptAnswer::Secret {
        value: Zeroizing::new(PASSWORD.into()),
        remember: false,
    })
    .await;
    assert!(updates.len() == 1 && !updates[0].saved);
    assert_eq!(backend.get(&acc).unwrap(), None);
}

/// Cut half way, both directions go on over a new connection.
#[tokio::test(flavor = "multi_thread")]
async fn interrupted_ftp_transfers_go_on() {
    use std::sync::atomic::Ordering::Relaxed;
    const SIZE: usize = 96 << 20;
    let data: Vec<u8> = (0..SIZE).map(|i| (i % 251) as u8).collect();
    let start = |root: std::path::PathBuf| async move {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let options = Options {
            tls: None,
            require_tls: false,
        };
        let addr = rt
            .spawn(async move { ftp_server::start(root, options).await })
            .await
            .unwrap();
        (rt, client(config(addr, Security::None)).await)
    };
    for direction in [Direction::Upload, Direction::Download] {
        let (remote, local) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (from, to) = match direction {
            Direction::Upload => (local.path(), remote.path()),
            Direction::Download => (remote.path(), local.path()),
        };
        std::fs::write(from.join("big"), &data).unwrap();
        let (server, ftp) = start(remote.path().to_path_buf()).await;
        let mut q = TransferQueue::new(None);
        q.add(1, direction, local.path().join("big"), "/big".into(), false);
        let rt = tokio::runtime::Handle::current();
        q.pump(1, &rt, |_| Some(ftp.clone()));
        let deadline = Instant::now() + Duration::from_secs(40);
        while q.jobs[0].progress.done.load(Relaxed) < 2 << 20 {
            assert!(Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        server.shutdown_background();
        while q.jobs[0].state == JobState::Running {
            assert!(Instant::now() < deadline);
            q.poll();
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(q.jobs[0].state, JobState::Waiting, "{direction:?}");
        let (server, ftp) = start(remote.path().to_path_buf()).await;
        while q.jobs[0].state.is_active() {
            assert!(Instant::now() < deadline, "{direction:?} did not finish");
            q.pump(1, &rt, |_| Some(ftp.clone()));
            q.poll();
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(q.jobs[0].state, JobState::Done);
        assert!(
            std::fs::read(to.join("big")).unwrap() == data,
            "{direction:?}"
        );
        assert!(
            q.jobs[0].progress.skipped.load(Relaxed) > 0,
            "{direction:?} started again"
        );
        server.shutdown_background();
    }
}
