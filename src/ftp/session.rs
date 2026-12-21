//! The connection task of an FTP/FTPS tab: asks for the password, logs in,
//! hands the file manager an [`FtpClient`], keeps the connection alive and
//! closes it on request.

use super::{connect, ConnectError, FtpClient, FtpConfig, Security};
use crate::core::session::{Protocol, SecretKind, SessionConfig};
use crate::security::{secret_answer, Slot};

use crate::sftp::Remote;
use crate::terminal::session::{
    ConnCommand, ConnEvent, ConnSender, ConnState, PendingPrompt, PromptAnswer, PromptKind, Secrets,
};
use rustls::pki_types::CertificateDer;
use std::time::Duration;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use zeroize::Zeroizing;

/// Wrong passwords accepted before giving up.
const MAX_LOGIN_ATTEMPTS: usize = 3;

pub struct FtpParams {
    pub session: SessionConfig,
    pub secrets: Secrets,
    /// Extra trusted root certificates (tests).
    pub extra_roots: Vec<CertificateDer<'static>>,
}

/// Starts the connection task; send [`ConnCommand::Close`] (or drop the
/// sender) to end it.
pub fn spawn(
    rt: &tokio::runtime::Handle,
    params: FtpParams,
    events: ConnSender,
) -> UnboundedSender<ConnCommand> {
    let (tx, rx) = unbounded_channel();
    rt.spawn(run(params, events, rx));
    tx
}

pub fn security_of(p: Protocol) -> Security {
    match p {
        Protocol::FtpsExplicit => Security::Explicit,
        Protocol::FtpsImplicit => Security::Implicit,
        _ => Security::None,
    }
}

fn secret_key(s: &SessionConfig) -> String {
    format!(
        "ftp-password:{}@{}:{}",
        s.username.trim(),
        s.host.trim(),
        s.port
    )
}

async fn run(params: FtpParams, events: ConnSender, mut rx: UnboundedReceiver<ConnCommand>) {
    let target = params.session.endpoint();
    let state = match session(params, &events, &mut rx).await {
        Ok(()) => {
            tracing::info!("ftp session to {target} closed");
            ConnState::Closed { error: None }
        }
        Err(e) => {
            tracing::info!("ftp session to {target} ended: {e:#}");
            ConnState::Closed {
                error: Some(format!("{e:#}")),
            }
        }
    };
    events.state(state);
}

/// Waits for the user's answer, or returns `None` if the tab asked to close.
async fn ask(
    events: &ConnSender,
    rx: &mut UnboundedReceiver<ConnCommand>,
    kind: PromptKind,
) -> Option<PromptAnswer> {
    let (p, answer) = PendingPrompt::new(kind);
    events.send(ConnEvent::Prompt(p));
    tokio::pin!(answer);
    loop {
        tokio::select! {
            a = &mut answer => return Some(a.unwrap_or(PromptAnswer::Cancel)),
            cmd = rx.recv() => match cmd {
                None | Some(ConnCommand::Close) => return None,
                Some(_) => {}
            },
        }
    }
}

async fn session(
    params: FtpParams,
    events: &ConnSender,
    rx: &mut UnboundedReceiver<ConnCommand>,
) -> anyhow::Result<()> {
    let s = &params.session;
    let security = security_of(s.protocol);
    let anonymous = s.username.trim().is_empty() || s.username.trim() == "anonymous";
    let key = secret_key(s);
    let mut cfg = FtpConfig {
        host: s.host.clone(),
        port: s.port,
        username: s.username.trim().to_string(),
        password: Zeroizing::new(String::new()),
        security,
        passive: s.ftp.passive,
        verify_tls: s.ftp.verify_tls,
        timeout: Duration::from_secs(u64::from(s.connect_timeout_secs.clamp(1, 600))),
        extra_roots: params.extra_roots.clone(),
    };

    let mut retry = false;
    let mut attempts = 0;
    let slot = Slot::new(key, s, SecretKind::Password);
    let mut remember = None;
    let conn = loop {
        if !anonymous {
            let recalled = if retry {
                None
            } else {
                slot.recall(&params.secrets).await
            };
            (cfg.password, remember) = match recalled {
                Some((p, _)) => (p, None),
                None => {
                    let offered = slot.offer_remember(&params.secrets);
                    let kind = PromptKind::Secret {
                        title: "FTP password".into(),
                        message: format!("Password for {}@{}", cfg.username, s.host),
                        retry,
                        remember: offered,
                    };
                    let Some(answer) = ask(events, rx, kind).await else {
                        return Ok(());
                    };
                    secret_answer(answer, offered).ok_or_else(|| anyhow::anyhow!("cancelled"))?
                }
            };
        }
        events.state(ConnState::Connecting(format!(
            "Connecting to {}:{} ({})…",
            s.host,
            s.port,
            security.label()
        )));
        let attempt = connect(&cfg);
        tokio::pin!(attempt);
        let result = loop {
            tokio::select! {
                r = &mut attempt => break r,
                cmd = rx.recv() => match cmd {
                    None | Some(ConnCommand::Close) => return Ok(()),
                    Some(_) => {}
                },
            }
        };
        match result {
            Ok(c) => {
                if !anonymous {
                    slot.accepted(&params.secrets, events, &cfg.password, remember)
                        .await;
                }
                break c;
            }
            Err(ConnectError::Login(msg)) if !anonymous => {
                slot.rejected(&params.secrets);
                attempts += 1;
                if attempts >= MAX_LOGIN_ATTEMPTS {
                    anyhow::bail!("{}", ConnectError::Login(msg));
                }
                retry = true;
            }
            Err(e) => anyhow::bail!("{e}"),
        }
    };

    let client = FtpClient::new(cfg, conn);
    events.send(ConnEvent::Sftp(Ok(Remote::Ftp(client.clone()))));
    events.state(ConnState::Connected);

    let every = match s.keepalive_secs {
        0 => Duration::from_secs(60),
        n => Duration::from_secs(u64::from(n).clamp(10, 600)),
    };
    let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + every, every);
    loop {
        tokio::select! {
            _ = tick.tick() => client.keepalive().await,
            cmd = rx.recv() => match cmd {
                None | Some(ConnCommand::Close) => break,
                Some(_) => {}
            },
        }
    }
    client.close().await;
    Ok(())
}
