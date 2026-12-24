//! The SSH connection task: TCP (optionally via proxy or jump hosts),
//! handshake with host-key verification, user authentication, then an
//! interactive shell on a PTY channel feeding the terminal.
//!
//! One task per connection. It talks to the UI only through
//! [`ConnSender`] (events, prompts) and its command channel (input, resize,
//! close). Secrets typed by the user are held in `Zeroizing` buffers and are
//! never logged.

use crate::core::forward::PortForward;
use crate::core::session::{AuthMethod, ProxyKind, SecretKind, SessionConfig};
use crate::core::settings::HostKeyPolicy;
use crate::security::{secret_answer, Slot};
use crate::ssh::forward::{self, Routes, Rules};
use crate::ssh::known_hosts::{self, HostKeyStatus, KnownHosts};
use crate::ssh::proxy;
use crate::ssh::resume::{self, Found};
use crate::ssh::stream::{Backlog, Buffered};
use crate::terminal::emulator::{Feeder, GridSize, SharedTerm};
use crate::terminal::session::{
    ConnCommand, ConnEvent, ConnSender, ConnState, HostKeyMismatch, PendingPrompt, PromptAnswer,
    PromptKind, Secrets, Sftp,
};
use anyhow::{anyhow, bail, Context as _};
use russh::client::{self, Handle, Handler, KeyboardInteractiveAuthResponse};
use russh::keys::{
    Algorithm, PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate,
};
use russh::{ChannelMsg, Disconnect, MethodKind, MethodSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use zeroize::Zeroizing;

/// Default when a session has no timeout set.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);
/// How often a password / passphrase may be retried.
const MAX_SECRET_ATTEMPTS: usize = 3;
/// Synchronized updates the program never ends are flushed after this.
const SYNC_FLUSH: Duration = Duration::from_millis(150);

/// A paste waits while more than this is on its way out.
const PASTE_AHEAD: usize = 32 * 1024;

pub struct SshParams {
    /// Jump hosts in order, then the target. Never empty.
    pub chain: Vec<SessionConfig>,
    pub known_hosts: KnownHosts,
    pub policy: HostKeyPolicy,
    pub size: GridSize,
    pub secrets: Secrets,
    /// Start an interactive shell (false for SFTP-only sessions).
    pub shell: bool,
    /// Open the SFTP subsystem right after connecting.
    pub open_sftp: bool,
    /// Run the shell in tmux under this name, to come back to it after a lost
    /// connection (see [`super::resume`]).
    pub resume: Option<String>,
    /// Session log the received output is copied to.
    pub log: crate::terminal::logging::SessionLog,
}

/// Starts a connection on `rt`. Returns the command channel for the
/// terminal session.
pub fn spawn(
    rt: &tokio::runtime::Handle,
    params: SshParams,
    term: SharedTerm,
    events: ConnSender,
) -> UnboundedSender<ConnCommand> {
    let (tx, rx) = unbounded_channel();
    rt.spawn(run(params, term, events, rx));
    tx
}

async fn run(
    params: SshParams,
    term: SharedTerm,
    events: ConnSender,
    rx: UnboundedReceiver<ConnCommand>,
) {
    let target = params
        .chain
        .last()
        .map(|c| c.endpoint())
        .unwrap_or_default();
    let result = session(params, term, &events, rx).await;
    let state = match result {
        Ok(()) => {
            tracing::info!("ssh session to {target} closed");
            ConnState::Closed { error: None }
        }
        Err(e) => {
            tracing::info!("ssh session to {target} ended: {e:#}");
            if is_interruption(&e) {
                events.send(ConnEvent::Interrupted);
            }
            ConnState::Closed {
                error: Some(format!("{e:#}")),
            }
        }
    };
    events.state(state);
}

// ----- interruptions ----------------------------------------------------------

/// A failure of the network rather than an answer of the server: trying
/// again can help. Shows only its message.
#[derive(Debug)]
struct Interruption(String);

impl std::fmt::Display for Interruption {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Interruption {}

fn interruption(message: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(Interruption(message.into()))
}

fn is_interruption(e: &anyhow::Error) -> bool {
    use std::io::ErrorKind as K;
    let network = |e: &std::io::Error| {
        matches!(
            e.kind(),
            K::ConnectionRefused
                | K::ConnectionReset
                | K::ConnectionAborted
                | K::HostUnreachable
                | K::NetworkUnreachable
                | K::NetworkDown
                | K::NotConnected
                | K::BrokenPipe
                | K::TimedOut
                | K::UnexpectedEof
        )
    };
    e.chain().any(|c| {
        c.is::<Interruption>()
            || c.downcast_ref::<std::io::Error>().is_some_and(network)
            || matches!(c.downcast_ref::<russh::Error>(), Some(russh::Error::IO(e)) if network(e))
    })
}

/// How often to look whether the computer has slept.
const SLEEP_CHECK: Duration = Duration::from_secs(5);
/// How long the server may take to answer after that.
const WAKE_ANSWER: Duration = Duration::from_secs(10);

/// More time passed than the check itself takes: the computer was asleep.
fn has_slept(passed: Duration) -> bool {
    passed > SLEEP_CHECK + Duration::from_secs(15)
}

/// Ends when the server no longer answers after the computer woke up. (The
/// keepalive finds a dead connection too, but takes minutes.)
async fn lost_in_sleep(handle: &Handle<ClientHandler>) {
    // The wall clock, because a monotonic one may stop during sleep.
    let mut last = std::time::SystemTime::now();
    loop {
        tokio::time::sleep(SLEEP_CHECK).await;
        let now = std::time::SystemTime::now();
        let passed = now.duration_since(last).unwrap_or_default();
        last = now;
        if has_slept(passed)
            && !matches!(
                tokio::time::timeout(WAKE_ANSWER, handle.send_ping()).await,
                Ok(Ok(()))
            )
        {
            return;
        }
    }
}

// ----- prompts ----------------------------------------------------------------

#[derive(Clone)]
struct Prompter {
    events: ConnSender,
    /// Connect timeouts are paused while the user is answering.
    prompting: Arc<AtomicBool>,
}

impl Prompter {
    async fn ask(&self, kind: PromptKind) -> PromptAnswer {
        let (p, rx) = PendingPrompt::new(kind);
        self.prompting.store(true, Ordering::SeqCst);
        self.events.send(ConnEvent::Prompt(p));
        let answer = rx.await.unwrap_or(PromptAnswer::Cancel);
        self.prompting.store(false, Ordering::SeqCst);
        answer
    }

    /// Asks for one secret. Returns it with the user's "Remember" choice
    /// (`None` if the checkbox was not offered).
    async fn secret(
        &self,
        title: &str,
        message: String,
        retry: bool,
        remember: Option<bool>,
    ) -> Option<(Zeroizing<String>, Option<bool>)> {
        let answer = self
            .ask(PromptKind::Secret {
                title: title.into(),
                message,
                retry,
                remember,
            })
            .await;
        secret_answer(answer, remember)
    }

    /// Recalls a secret (tab memory, then the credential store) or asks for
    /// it. The second value is the "Remember" choice to apply once the
    /// secret has worked.
    async fn obtain(
        &self,
        slot: &Slot,
        secrets: &Secrets,
        title: &str,
        message: String,
        retry: bool,
    ) -> Option<(Zeroizing<String>, Option<bool>)> {
        if !retry {
            if let Some((v, _)) = slot.recall(secrets).await {
                return Some((v, None));
            }
        }
        self.secret(title, message, retry, slot.offer_remember(secrets))
            .await
    }
}

/// Runs `fut` with a timeout that does not count time spent in prompts.
async fn timed<T>(
    limit: Duration,
    p: &Prompter,
    fut: impl Future<Output = T>,
) -> anyhow::Result<T> {
    let tick = Duration::from_millis(100);
    let mut waited = Duration::ZERO;
    tokio::pin!(fut);
    loop {
        tokio::select! {
            r = &mut fut => return Ok(r),
            _ = tokio::time::sleep(tick) => {
                if !p.prompting.load(Ordering::SeqCst) {
                    waited += tick;
                    if waited >= limit {
                        return Err(interruption(format!(
                            "timed out after {} s",
                            limit.as_secs()
                        )));
                    }
                }
            }
        }
    }
}

// ----- host key verification -----------------------------------------------

enum Refusal {
    Mismatch(HostKeyMismatch),
    Strict { fingerprint: String },
    Declined,
}

pub struct ClientHandler {
    host: String,
    port: u16,
    known_hosts: KnownHosts,
    policy: HostKeyPolicy,
    prompter: Prompter,
    refusal: Arc<Mutex<Option<Refusal>>>,
    /// Remote port forwardings (only the last hop has any).
    routes: Routes,
}

impl ClientHandler {
    fn refuse(&self, r: Refusal) {
        if let Ok(mut slot) = self.refusal.lock() {
            *slot = Some(r);
        }
    }
}

impl Handler for ClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let key = match server_key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
            PublicKeyOrCertificate::Certificate(c) => PublicKey::new(c.public_key().clone(), ""),
        };
        let fingerprint = known_hosts::fingerprint(&key);
        let algorithm = key.algorithm().as_str().to_string();
        match self.known_hosts.check(&self.host, self.port, &key) {
            HostKeyStatus::Trusted => Ok(true),
            HostKeyStatus::Changed { file, line } => {
                tracing::warn!(
                    "host key for {}:{} does not match {}:{line}",
                    self.host,
                    self.port,
                    file.display()
                );
                let in_own_file = file == self.known_hosts.own_file();
                self.refuse(Refusal::Mismatch(HostKeyMismatch {
                    host: self.host.clone(),
                    port: self.port,
                    algorithm,
                    fingerprint,
                    file,
                    line,
                    in_own_file,
                }));
                Ok(false)
            }
            HostKeyStatus::Unknown { .. } if self.policy == HostKeyPolicy::Strict => {
                self.refuse(Refusal::Strict { fingerprint });
                Ok(false)
            }
            HostKeyStatus::Unknown { other } => {
                let answer = self
                    .prompter
                    .ask(PromptKind::HostKey {
                        host: self.host.clone(),
                        port: self.port,
                        algorithm,
                        fingerprint,
                        other_known: other,
                    })
                    .await;
                match answer {
                    PromptAnswer::TrustAndSave => {
                        if let Err(e) = self.known_hosts.trust(&self.host, self.port, &key) {
                            tracing::warn!("could not record host key: {e:#}");
                        }
                        Ok(true)
                    }
                    PromptAnswer::TrustOnce => Ok(true),
                    _ => {
                        self.refuse(Refusal::Declined);
                        Ok(false)
                    }
                }
            }
        }
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: russh::Channel<client::Msg>,
        _connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        self.routes.accept(channel, connected_port, reply);
        Ok(())
    }

    async fn auth_banner(
        &mut self,
        banner: &str,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let text = banner.trim();
        if !text.is_empty() {
            self.prompter
                .events
                .send(ConnEvent::Banner(text.chars().take(4000).collect()));
        }
        Ok(())
    }
}

// ----- connection -------------------------------------------------------------

fn timeout_of(cfg: &SessionConfig) -> Duration {
    if cfg.connect_timeout_secs == 0 {
        DEFAULT_TIMEOUT
    } else {
        Duration::from_secs(cfg.connect_timeout_secs.into())
    }
}

/// How long a server may be silent before the connection is given up. Until
/// then the terminal stands still and goes on where it was once the network
/// (a VPN, say) is back, as TCP itself allows.
const PATIENCE_SECS: u32 = 10 * 60;

/// Unanswered keepalives that end a connection.
fn keepalive_max(interval: u32) -> usize {
    (PATIENCE_SECS / interval.max(1)).max(3) as usize
}

/// `known`: algorithms of the host's recorded keys, which are asked for first
/// (as OpenSSH does). Otherwise someone in between could offer a key of
/// another kind and pass as a host never seen before.
fn client_config(cfg: &SessionConfig, known: &[Algorithm]) -> Arc<client::Config> {
    let mut preferred = russh::Preferred::DEFAULT;
    let rsa = |a: &Algorithm| matches!(a, Algorithm::Rsa { .. });
    let same = |a: &Algorithm| known.iter().any(|k| k == a || (rsa(k) && rsa(a)));
    preferred.key.to_mut().sort_by_key(|a| !same(a));
    Arc::new(client::Config {
        keepalive_interval: (cfg.keepalive_secs > 0)
            .then(|| Duration::from_secs(cfg.keepalive_secs.into())),
        keepalive_max: keepalive_max(cfg.keepalive_secs),
        inactivity_timeout: None,
        nodelay: true,
        preferred,
        ..Default::default()
    })
}

/// Connects through every hop of the chain and authenticates on each.
/// Earlier handles must stay alive: they carry the tunnels.
async fn establish(
    params: &SshParams,
    prompter: &Prompter,
    routes: &Routes,
) -> anyhow::Result<(Vec<Arc<Handle<ClientHandler>>>, Backlog)> {
    let events = &prompter.events;
    let hops = params.chain.len();
    let mut handles: Vec<Arc<Handle<ClientHandler>>> = Vec::with_capacity(hops);
    let mut backlog = Backlog::default();
    for (i, cfg) in params.chain.iter().enumerate() {
        let endpoint = cfg.endpoint();
        let hop = if hops > 1 {
            format!(" (hop {}/{hops})", i + 1)
        } else {
            String::new()
        };
        events.state(ConnState::Connecting(format!(
            "Connecting to {}:{}{hop}…",
            cfg.host, cfg.port
        )));
        let limit = timeout_of(cfg);
        let refusal = Arc::new(Mutex::new(None));
        let handler = ClientHandler {
            host: cfg.host.clone(),
            port: cfg.port,
            known_hosts: params.known_hosts.clone(),
            policy: params.policy,
            prompter: prompter.clone(),
            refusal: refusal.clone(),
            routes: if i + 1 == hops {
                routes.clone()
            } else {
                Routes::default()
            },
        };
        let config = client_config(cfg, &params.known_hosts.algorithms(&cfg.host, cfg.port));
        let connected = if let Some(prev) = handles.last() {
            let channel = timed(
                limit,
                prompter,
                prev.channel_open_direct_tcpip(cfg.host.clone(), cfg.port.into(), "127.0.0.1", 0),
            )
            .await?
            .map_err(|e| {
                interruption(format!(
                    "the jump host could not reach {}:{}: {e}",
                    cfg.host, cfg.port
                ))
            })?;
            let (stream, waiting) = Buffered::new(channel.into_stream());
            backlog = waiting;
            timed(
                limit,
                prompter,
                client::connect_stream(config, stream, handler),
            )
            .await?
        } else {
            let proxy_password = proxy_password(cfg, prompter, &params.secrets).await?;
            let reached = timed(
                limit,
                prompter,
                proxy::connect(
                    &cfg.proxy,
                    proxy_password.as_ref().map(|(_, p, _)| p.as_str()),
                    &cfg.host,
                    cfg.port,
                ),
            )
            .await
            .with_context(|| format!("could not reach {}:{}", cfg.host, cfg.port))?;
            if let Some((slot, p, remember)) = &proxy_password {
                match &reached {
                    Ok(_) => {
                        slot.accepted(&params.secrets, &prompter.events, p, *remember)
                            .await
                    }
                    Err(_) => slot.rejected(&params.secrets),
                }
            }
            let tcp = reached.map_err(|e| {
                let direct = cfg.proxy.kind == ProxyKind::None;
                let e = anyhow::Error::new(e)
                    .context(format!("could not reach {}:{}", cfg.host, cfg.port));
                // With a proxy it may be an answer, such as a wrong password;
                // `is_interruption` tells by the kind of error.
                if direct {
                    interruption(format!("{e:#}"))
                } else {
                    e
                }
            })?;
            let (stream, waiting) = Buffered::new(tcp);
            backlog = waiting;
            timed(
                limit,
                prompter,
                client::connect_stream(config, stream, handler),
            )
            .await?
        };
        let mut handle = match connected {
            Ok(h) => h,
            Err(e) => {
                let refused = refusal.lock().ok().and_then(|mut r| r.take());
                return Err(match refused {
                    Some(Refusal::Mismatch(m)) => {
                        let msg = format!(
                            "The host key of {}:{} has CHANGED ({} {}). This can mean someone is \
                             intercepting the connection. Connection refused.",
                            m.host, m.port, m.algorithm, m.fingerprint
                        );
                        events.send(ConnEvent::HostKeyMismatch(m));
                        anyhow!(msg)
                    }
                    Some(Refusal::Strict { fingerprint }) => anyhow!(
                        "{}:{} is not in known_hosts and the host key policy is strict \
                         (offered key {fingerprint})",
                        cfg.host,
                        cfg.port
                    ),
                    Some(Refusal::Declined) => {
                        anyhow!("host key not trusted; connection cancelled")
                    }
                    None => interruption(format!(
                        "SSH handshake with {}:{} failed: {e}",
                        cfg.host, cfg.port
                    )),
                });
            }
        };
        events.state(ConnState::Connecting(format!(
            "Authenticating {endpoint}{hop}…"
        )));
        authenticate(&mut handle, cfg, prompter, &params.secrets).await?;
        tracing::info!("authenticated to {endpoint}");
        handles.push(Arc::new(handle));
    }
    Ok((handles, backlog))
}

/// The proxy password (if the proxy needs one), with what to do once the
/// proxy has accepted it.
async fn proxy_password(
    cfg: &SessionConfig,
    prompter: &Prompter,
    secrets: &Secrets,
) -> anyhow::Result<Option<(Slot, Zeroizing<String>, Option<bool>)>> {
    if cfg.proxy.kind == ProxyKind::None || cfg.proxy.username.is_empty() {
        return Ok(None);
    }
    let key = format!(
        "proxy:{}@{}:{}",
        cfg.proxy.username, cfg.proxy.host, cfg.proxy.port
    );
    let slot = Slot::new(key, cfg, SecretKind::ProxyPassword);
    let (p, remember) = prompter
        .obtain(
            &slot,
            secrets,
            "Proxy password",
            format!(
                "Password for {} on proxy {}:{}",
                cfg.proxy.username, cfg.proxy.host, cfg.proxy.port
            ),
            false,
        )
        .await
        .ok_or_else(|| anyhow!("cancelled"))?;
    Ok(Some((slot, p, remember)))
}

// ----- authentication ---------------------------------------------------------

enum Outcome {
    Success,
    Failed(MethodSet),
}

fn method_names(m: &MethodSet) -> String {
    let names: Vec<&str> = m.iter().map(<&'static str>::from).collect();
    if names.is_empty() {
        "none".into()
    } else {
        names.join(", ")
    }
}

async fn authenticate(
    h: &mut Handle<ClientHandler>,
    cfg: &SessionConfig,
    p: &Prompter,
    secrets: &Secrets,
) -> anyhow::Result<()> {
    if cfg.username.trim().is_empty() {
        bail!(
            "no user name is set for {}; edit the session and enter one",
            cfg.host
        );
    }
    let first = match cfg.auth {
        AuthMethod::Password => auth_password(h, cfg, p, secrets).await?,
        AuthMethod::PublicKey => auth_key(h, cfg, p, secrets).await?,
        AuthMethod::Agent => auth_agent(h, cfg).await?,
        AuthMethod::KeyboardInteractive => auth_keyboard(h, cfg, p).await?,
    };
    let remaining = match first {
        Outcome::Success => return Ok(()),
        Outcome::Failed(r) => r,
    };
    // Like OpenSSH, continue with the interactive methods the server still
    // offers (also covers two-factor setups: key first, then a code).
    let fallback = if cfg.auth != AuthMethod::KeyboardInteractive
        && remaining.contains(&MethodKind::KeyboardInteractive)
    {
        Some(auth_keyboard(h, cfg, p).await?)
    } else if cfg.auth != AuthMethod::Password && remaining.contains(&MethodKind::Password) {
        Some(auth_password(h, cfg, p, secrets).await?)
    } else {
        None
    };
    match fallback {
        Some(Outcome::Success) => Ok(()),
        Some(Outcome::Failed(r)) => bail!(
            "permission denied for {}@{} (server accepts: {})",
            cfg.username,
            cfg.host,
            method_names(&r)
        ),
        None => bail!(
            "permission denied for {}@{} using {} (server accepts: {})",
            cfg.username,
            cfg.host,
            cfg.auth.label().to_lowercase(),
            method_names(&remaining)
        ),
    }
}

async fn auth_password(
    h: &mut Handle<ClientHandler>,
    cfg: &SessionConfig,
    p: &Prompter,
    secrets: &Secrets,
) -> anyhow::Result<Outcome> {
    let key = format!("pw:{}@{}:{}", cfg.username, cfg.host, cfg.port);
    let slot = Slot::new(key, cfg, SecretKind::Password);
    for attempt in 0..MAX_SECRET_ATTEMPTS {
        let (password, remember) = p
            .obtain(
                &slot,
                secrets,
                "Password",
                format!("Password for {}@{}", cfg.username, cfg.host),
                attempt > 0,
            )
            .await
            .ok_or_else(|| anyhow!("authentication cancelled"))?;
        let result = h
            .authenticate_password(cfg.username.clone(), password.as_str())
            .await?;
        match result {
            client::AuthResult::Success => {
                slot.accepted(secrets, &p.events, &password, remember).await;
                return Ok(Outcome::Success);
            }
            client::AuthResult::Failure {
                remaining_methods, ..
            } => {
                slot.rejected(secrets);
                if !remaining_methods.contains(&MethodKind::Password) {
                    return Ok(Outcome::Failed(remaining_methods));
                }
            }
        }
    }
    bail!("permission denied: wrong password ({MAX_SECRET_ATTEMPTS} attempts)")
}

fn expand_home(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix("~/").or_else(|| s.strip_prefix("~\\")) {
        if let Some(d) = directories::BaseDirs::new() {
            return d.home_dir().join(rest);
        }
    }
    path.to_path_buf()
}

fn default_key_files() -> Vec<PathBuf> {
    let Some(d) = directories::BaseDirs::new() else {
        return Vec::new();
    };
    let ssh = d.home_dir().join(".ssh");
    ["id_ed25519", "id_ecdsa", "id_rsa"]
        .iter()
        .map(|n| ssh.join(n))
        .filter(|p| p.is_file())
        .collect()
}

/// Loads a private key, asking for its passphrase if it is encrypted (or
/// using the one saved for the session).
async fn load_key(
    path: &Path,
    cfg: &SessionConfig,
    p: &Prompter,
    secrets: &Secrets,
) -> anyhow::Result<PrivateKey> {
    match russh::keys::load_secret_key(path, None) {
        Ok(k) => return Ok(k),
        Err(russh::keys::Error::KeyIsEncrypted) => {}
        Err(e) => bail!("could not read private key {}: {e}", path.display()),
    }
    let slot = Slot::new(
        format!("key:{}", path.display()),
        cfg,
        SecretKind::Passphrase,
    );
    for attempt in 0..MAX_SECRET_ATTEMPTS {
        let (pass, remember) = p
            .obtain(
                &slot,
                secrets,
                "Key passphrase",
                format!("Passphrase for key {}", path.display()),
                attempt > 0,
            )
            .await
            .ok_or_else(|| anyhow!("authentication cancelled"))?;
        match russh::keys::load_secret_key(path, Some(pass.as_str())) {
            Ok(k) => {
                slot.accepted(secrets, &p.events, &pass, remember).await;
                return Ok(k);
            }
            Err(_) => slot.rejected(secrets),
        }
    }
    bail!(
        "wrong passphrase for {} ({MAX_SECRET_ATTEMPTS} attempts)",
        path.display()
    )
}

async fn rsa_hash(
    h: &Handle<ClientHandler>,
    key: &PublicKey,
) -> anyhow::Result<Option<russh::keys::HashAlg>> {
    if key.algorithm().is_rsa() {
        Ok(h.best_supported_rsa_hash().await?.flatten())
    } else {
        Ok(None)
    }
}

async fn auth_key(
    h: &mut Handle<ClientHandler>,
    cfg: &SessionConfig,
    p: &Prompter,
    secrets: &Secrets,
) -> anyhow::Result<Outcome> {
    let files = match &cfg.private_key_path {
        Some(path) if !path.as_os_str().is_empty() => vec![expand_home(path)],
        _ => default_key_files(),
    };
    if files.is_empty() {
        bail!("no private key file is set for this session and none was found in ~/.ssh");
    }
    let mut remaining = MethodSet::empty();
    for file in files {
        let key = load_key(&file, cfg, p, secrets).await?;
        let hash = rsa_hash(h, key.public_key()).await?;
        let result = h
            .authenticate_publickey(
                cfg.username.clone(),
                PrivateKeyWithHashAlg::new(Arc::new(key), hash),
            )
            .await?;
        match result {
            client::AuthResult::Success => return Ok(Outcome::Success),
            client::AuthResult::Failure {
                remaining_methods, ..
            } => {
                let more = remaining_methods.contains(&MethodKind::PublicKey);
                remaining = remaining_methods;
                if !more {
                    break;
                }
            }
        }
    }
    Ok(Outcome::Failed(remaining))
}

type DynAgent = russh::keys::agent::client::AgentClient<
    Box<dyn russh::keys::agent::client::AgentStream + Send + Unpin + 'static>,
>;

async fn connect_agent() -> anyhow::Result<DynAgent> {
    use russh::keys::agent::client::AgentClient;
    #[cfg(unix)]
    {
        Ok(AgentClient::connect_env()
            .await
            .context("no SSH agent found (SSH_AUTH_SOCK is not set or not reachable)")?
            .dynamic())
    }
    #[cfg(windows)]
    {
        match AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await {
            Ok(a) => Ok(a.dynamic()),
            Err(_) => Ok(AgentClient::connect_pageant()
                .await
                .context(
                    "no SSH agent found (neither the OpenSSH agent service nor Pageant is running)",
                )?
                .dynamic()),
        }
    }
}

async fn auth_agent(h: &mut Handle<ClientHandler>, cfg: &SessionConfig) -> anyhow::Result<Outcome> {
    let mut agent = connect_agent().await?;
    let identities = agent
        .request_identities()
        .await
        .context("the SSH agent did not list its keys")?;
    if identities.is_empty() {
        bail!("the SSH agent holds no keys");
    }
    let mut remaining = MethodSet::empty();
    for id in identities {
        let public = id.public_key().into_owned();
        let hash = rsa_hash(h, &public).await?;
        match h
            .authenticate_publickey_with(cfg.username.clone(), public, hash, &mut agent)
            .await
        {
            Ok(client::AuthResult::Success) => return Ok(Outcome::Success),
            Ok(client::AuthResult::Failure {
                remaining_methods, ..
            }) => {
                let more = remaining_methods.contains(&MethodKind::PublicKey);
                remaining = remaining_methods;
                if !more {
                    break;
                }
            }
            Err(e) => tracing::warn!("agent key was not usable: {e}"),
        }
    }
    Ok(Outcome::Failed(remaining))
}

async fn auth_keyboard(
    h: &mut Handle<ClientHandler>,
    cfg: &SessionConfig,
    p: &Prompter,
) -> anyhow::Result<Outcome> {
    let mut response = h
        .authenticate_keyboard_interactive_start(cfg.username.clone(), None::<String>)
        .await?;
    for _round in 0..16 {
        match response {
            KeyboardInteractiveAuthResponse::Success => return Ok(Outcome::Success),
            KeyboardInteractiveAuthResponse::Failure {
                remaining_methods, ..
            } => return Ok(Outcome::Failed(remaining_methods)),
            KeyboardInteractiveAuthResponse::InfoRequest {
                name,
                instructions,
                prompts,
            } => {
                let answers: Vec<String> = if prompts.is_empty() {
                    Vec::new()
                } else {
                    let title = if name.trim().is_empty() {
                        format!("Login to {}@{}", cfg.username, cfg.host)
                    } else {
                        name
                    };
                    let kind = PromptKind::KeyboardInteractive {
                        title,
                        instructions,
                        prompts: prompts.into_iter().map(|q| (q.prompt, q.echo)).collect(),
                    };
                    match p.ask(kind).await {
                        PromptAnswer::Values(v) => v.iter().map(|s| s.to_string()).collect(),
                        _ => bail!("authentication cancelled"),
                    }
                };
                response = h.authenticate_keyboard_interactive_respond(answers).await?;
            }
        }
    }
    bail!("the server kept asking keyboard-interactive questions; giving up")
}

// ----- interactive shell -----------------------------------------------------

/// Quotes `s` for a POSIX shell. A leading `~/` stays unquoted so it expands.
pub fn shell_quote_path(s: &str) -> String {
    let q = |t: &str| format!("'{}'", t.replace('\'', r"'\''"));
    if s == "~" {
        "~".into()
    } else if let Some(rest) = s.strip_prefix("~/") {
        format!("~/{}", q(rest))
    } else {
        q(s)
    }
}

/// Commands typed into the shell right after it starts.
pub fn startup_input(cfg: &SessionConfig) -> String {
    let mut init = String::new();
    let dir = cfg.remote_directory.trim();
    if !dir.is_empty() {
        init.push_str(&format!("cd {}\n", shell_quote_path(dir)));
    }
    let cmd = cfg.startup_command.trim();
    if !cmd.is_empty() {
        init.push_str(cmd);
        init.push('\n');
    }
    init
}

/// Drains commands until the UI closes the session; remembers resizes and
/// changed port forwardings.
async fn wait_for_close(
    rx: &mut UnboundedReceiver<ConnCommand>,
    size: &mut GridSize,
    forwards: &mut Vec<PortForward>,
    open_sftp: &mut bool,
) {
    loop {
        match rx.recv().await {
            Some(ConnCommand::Resize(s)) => *size = s,
            Some(ConnCommand::Input(_) | ConnCommand::Paste(_)) => {}
            Some(ConnCommand::OpenSftp) => *open_sftp = true,
            Some(ConnCommand::Forwards(f)) => *forwards = f,
            Some(ConnCommand::Close) | None => return,
        }
    }
}

/// Longest wait for the SFTP subsystem to start.
const SFTP_START_TIMEOUT: Duration = Duration::from_secs(20);

/// Opens the SFTP subsystem on a new channel of the existing transport.
async fn open_sftp(handle: &Handle<ClientHandler>) -> anyhow::Result<Sftp> {
    let start = async {
        let channel = handle
            .channel_open_session()
            .await
            .context("the server refused a channel for SFTP")?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .context("the server does not offer SFTP")?;
        let sftp = russh_sftp::client::SftpSession::new(channel.into_stream())
            .await
            .map_err(|e| anyhow!("SFTP did not start: {e}"))?;
        anyhow::Ok(Arc::new(sftp))
    };
    tokio::time::timeout(SFTP_START_TIMEOUT, start)
        .await
        .map_err(|_| anyhow!("the server did not start SFTP (is the sftp subsystem enabled?)"))?
}

async fn send_sftp(handle: &Handle<ClientHandler>, events: &ConnSender) {
    let r = open_sftp(handle).await.map_err(|e| {
        tracing::info!("sftp: {e:#}");
        format!("{e:#}")
    });
    events.send(ConnEvent::Sftp(r.map(crate::sftp::Remote::Sftp)));
}

/// A connection used only for file transfer: no shell, SFTP is required.
async fn sftp_only(
    handle: &Handle<ClientHandler>,
    events: &ConnSender,
    rx: &mut UnboundedReceiver<ConnCommand>,
    ports: &Rules,
) -> anyhow::Result<()> {
    let sftp = open_sftp(handle).await?;
    events.send(ConnEvent::Sftp(Ok(crate::sftp::Remote::Sftp(sftp))));
    events.state(ConnState::Connected);
    let mut check = tokio::time::interval(Duration::from_secs(1));
    let asleep = lost_in_sleep(handle);
    tokio::pin!(asleep);
    loop {
        tokio::select! {
                   _ = &mut asleep => return Err(interruption("connection lost")),
                   cmd = rx.recv() => match cmd {
                       Some(ConnCommand::OpenSftp) => send_sftp(handle, events).await,
                       Some(ConnCommand::Forwards(f)) => {
        let _ = ports.send(f);
        }
                       Some(ConnCommand::Input(_) | ConnCommand::Paste(_) | ConnCommand::Resize(_)) => {}
                       Some(ConnCommand::Close) | None => {
                           let _ = handle
                               .disconnect(Disconnect::ByApplication, "closed by user", "en")
                               .await;
                           return Ok(());
                       }
                   },
                   _ = check.tick() => {
                       if handle.is_closed() {
                           return Err(interruption("connection lost"));
                       }
                   }
               }
    }
}

/// Sends keystrokes, pastes and size changes, in order. Ends with an error
/// when the connection does.
async fn write_input(
    channel: russh::ChannelWriteHalf<russh::client::Msg>,
    backlog: Backlog,
    mut rx: UnboundedReceiver<ConnCommand>,
    events: ConnSender,
) -> Result<(), russh::Error> {
    while let Some(cmd) = rx.recv().await {
        match cmd {
            ConnCommand::Input(bytes) => channel.data_bytes(bytes.into_owned()).await?,
            ConnCommand::Paste(mut paste) => {
                loop {
                    // What was handed over cannot be cancelled any more.
                    backlog.at_most(PASTE_AHEAD).await;
                    let Some(b) = paste.next_chunk() else { break };
                    channel.data_bytes(b).await?;
                }
                drop(paste);
                events.repaint();
            }
            ConnCommand::Resize(s) => {
                channel
                    .window_change(s.cols.into(), s.rows.into(), 0, 0)
                    .await?;
            }
            ConnCommand::OpenSftp | ConnCommand::Forwards(_) | ConnCommand::Close => {}
        }
    }
    Ok(())
}

async fn session(
    params: SshParams,
    term: SharedTerm,
    events: &ConnSender,
    mut rx: UnboundedReceiver<ConnCommand>,
) -> anyhow::Result<()> {
    let prompter = Prompter {
        events: events.clone(),
        prompting: Arc::default(),
    };
    let mut size = params.size;
    let mut open_sftp = params.open_sftp;
    let mut forwards = params
        .chain
        .last()
        .map(|c| c.forwards.clone())
        .unwrap_or_default();
    let routes = Routes::default();
    let (handles, backlog) = tokio::select! {
        r = establish(&params, &prompter, &routes) => r?,
        _ = wait_for_close(&mut rx, &mut size, &mut forwards, &mut open_sftp) => return Ok(()),
    };
    let handle = handles.last().ok_or_else(|| anyhow!("no connection"))?;
    let target = params.chain.last().ok_or_else(|| anyhow!("no target"))?;

    let ports = forward::start(handle.clone(), routes, events.clone());

    if !params.shell {
        let _ = ports.send(forwards);
        return sftp_only(handle, events, &mut rx, &ports).await;
    }

    let channel = handle
        .channel_open_session()
        .await
        .context("the server refused to open a session channel")?;
    let term_type = if target.terminal_type.trim().is_empty() {
        "xterm-256color"
    } else {
        target.terminal_type.trim()
    };
    channel
        .request_pty(
            true,
            term_type,
            size.cols.into(),
            size.rows.into(),
            0,
            0,
            &[],
        )
        .await
        .context("could not allocate a terminal on the server")?;
    let found = match &params.resume {
        Some(name) => Some((name, resume::look(handle, name).await)),
        None => None,
    };
    let mut kept = None;
    match found {
        Some((name, Found::New | Found::Running)) => {
            channel.exec(true, resume::attach_command(name)).await
        }
        _ => channel.request_shell(true).await,
    }
    .context("the server refused to start a shell")?;
    match found {
        Some((_, Found::Unavailable)) => Feeder::default().feed(
            &term,
            b"\x1b[2m--- tmux was not found on this server: a lost connection \
              will start a new shell ---\x1b[0m\r\n",
        ),
        Some((name, _)) => kept = Some(resume::Shell::new(name.clone())),
        None => {}
    }
    events.state(ConnState::Connected);

    // A shell that was kept has run these already.
    let init = match found {
        Some((_, Found::Running)) => String::new(),
        _ => startup_input(target),
    };
    if !init.is_empty() {
        channel.data(init.as_bytes()).await?;
    }
    if open_sftp {
        send_sftp(handle, events).await;
    }
    let _ = ports.send(forwards);

    // Writing waits while the server does not read (a large paste). Output
    // must still be read meanwhile, or both sides wait for each other, so
    // the two directions run separately.
    let (mut channel, writer) = channel.split();
    let (input, input_rx) = tokio::sync::mpsc::unbounded_channel();
    let mut can_write = true;
    let mut writing = tokio::spawn(write_input(writer, backlog, input_rx, events.clone()));

    let asleep = lost_in_sleep(handle);
    tokio::pin!(asleep);
    let mut feeder = Feeder::default();
    let mut closed_by_server = false;
    let mut exit_status = None;
    loop {
        let sync_pending = feeder.sync_pending();
        tokio::select! {
                   msg = channel.wait() => match msg {
                       Some(ChannelMsg::Data { data }) => {
                           feeder.feed(&term, &data);
                           crate::terminal::logging::log_output(&params.log, &data);
                           events.repaint();
                       }
                       Some(ChannelMsg::ExtendedData { data, .. }) => {
                           feeder.feed(&term, &data);
                           crate::terminal::logging::log_output(&params.log, &data);
                           events.repaint();
                       }
                       Some(ChannelMsg::ExitStatus { exit_status: s }) => exit_status = Some(s),
                       Some(ChannelMsg::Close) => {
                           closed_by_server = true;
                           break;
                       }
                       Some(_) => {}
                       None => break,
                   },
                   cmd = rx.recv() => match cmd {
                       Some(c @ (ConnCommand::Input(_) | ConnCommand::Paste(_) | ConnCommand::Resize(_))) => {
                           let _ = input.send(c);
                       }
                       Some(ConnCommand::OpenSftp) => send_sftp(handle, events).await,
                       Some(ConnCommand::Forwards(f)) => {
        let _ = ports.send(f);
        }
                       Some(ConnCommand::Close) | None => {
                           writing.abort();
                           if let Some(shell) = kept.take() {
                               shell.end(handle).await;
                           }
                           let _ = handle
                               .disconnect(Disconnect::ByApplication, "closed by user", "en")
                               .await;
                           return Ok(());
                       }
                   },
                   _ = &mut asleep => break,
                   // Writing failed: the connection is going away. What the server
                   // still sent (an exit status, say) is read before ending.
                   _ = &mut writing, if can_write => can_write = false,
                   _ = tokio::time::sleep(SYNC_FLUSH), if sync_pending => {
                       feeder.flush_sync(&term);
                       events.repaint();
                   }
               }
    }
    if feeder.sync_pending() {
        feeder.flush_sync(&term);
    }
    let _ = handle.disconnect(Disconnect::ByApplication, "", "en").await;
    if closed_by_server || exit_status.is_some() {
        match exit_status {
            Some(s) if s != 0 => tracing::info!("remote shell exited with status {s}"),
            _ => {}
        }
        Ok(())
    } else {
        Err(interruption("connection lost"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_network_failures_are_interruptions() {
        let io = |k| anyhow::Error::new(std::io::Error::from(k)).context("could not reach x");
        assert!(is_interruption(&io(std::io::ErrorKind::ConnectionReset)));
        assert!(is_interruption(&interruption("lost").context("outer")));
        // A missing key file, a refused login.
        assert!(!is_interruption(&io(std::io::ErrorKind::NotFound)));
        assert!(!is_interruption(&anyhow!("the server refused the login")));
    }

    #[test]
    fn a_silent_server_gets_about_ten_minutes() {
        assert_eq!(keepalive_max(30), 20);
        assert_eq!(keepalive_max(60), 10);
        assert_eq!(keepalive_max(3600), 3);
        assert_eq!(keepalive_max(0), 600);
    }

    #[test]
    fn sleep_is_told_from_a_late_timer() {
        assert!(!has_slept(SLEEP_CHECK + Duration::from_secs(3)));
        assert!(has_slept(Duration::from_secs(600)));
    }

    #[test]
    fn quoting_keeps_tilde_expansion() {
        assert_eq!(shell_quote_path("/var/www"), "'/var/www'");
        assert_eq!(shell_quote_path("~"), "~");
        assert_eq!(shell_quote_path("~/my dir"), "~/'my dir'");
        assert_eq!(shell_quote_path("it's"), r"'it'\''s'");
    }

    #[test]
    fn startup_input_combines_dir_and_command() {
        let mut s = SessionConfig::new("x", crate::core::session::Protocol::Ssh);
        assert_eq!(startup_input(&s), "");
        s.remote_directory = "/srv".into();
        s.startup_command = "uptime".into();
        assert_eq!(startup_input(&s), "cd '/srv'\nuptime\n");
    }
}
