//! FTP and FTPS (explicit and implicit) on top of `suppaftp`.
//!
//! * [`FtpConn`] is one logged-in control connection with the file
//!   operations the file manager and the transfer queue need.
//! * [`FtpClient`] is what a tab holds: the connection settings plus one
//!   shared "browse" connection, reopened when the server dropped it.
//!   Transfers open a connection of their own ([`FtpClient::open`]), so
//!   several can run at once and browsing never waits for a transfer.
//! * [`session`] runs a tab's connection: password prompt, login, keepalive.
//!
//! Security rules:
//! * Explicit FTPS sends `AUTH TLS` before anything else; if the server
//!   refuses, the connection fails. It is never continued in plain text.
//! * Certificates are verified unless the session says otherwise (see
//!   [`tls`]).
//! * The library is built with logging compiled out (`no-log`), so `PASS`
//!   never reaches a log; RustermX itself never logs the password.

pub mod session;
pub mod tls;

use crate::sftp::{remote_join, remote_name, remote_parent, Entry};
use anyhow::{anyhow, bail, Context as _};
use rustls::pki_types::CertificateDer;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};
use suppaftp::list::{File, ListParser, PosixPexQuery};
use suppaftp::tokio::{AsyncRustlsConnector, AsyncRustlsFtpStream};
use suppaftp::types::FileType;
use suppaftp::{FtpError, Mode, Status};
use tokio::net::TcpStream;
use zeroize::Zeroizing;

/// The control-connection type. The TLS stream type is used for plain FTP
/// too: it only matters once TLS is switched on.
pub type FtpStream = AsyncRustlsFtpStream;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Security {
    /// Plain FTP: nothing is encrypted.
    None,
    /// `AUTH TLS` on the normal port (usually 21).
    Explicit,
    /// TLS from the first byte (usually port 990).
    Implicit,
}

impl Security {
    pub fn label(self) -> &'static str {
        match self {
            Security::None => "FTP (unencrypted)",
            Security::Explicit => "FTPS (explicit TLS)",
            Security::Implicit => "FTPS (implicit TLS)",
        }
    }
}

/// Everything needed to open a connection.
#[derive(Clone)]
pub struct FtpConfig {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: Zeroizing<String>,
    pub security: Security,
    pub passive: bool,
    pub verify_tls: bool,
    /// Limit for connecting and logging in.
    pub timeout: Duration,
    /// Trusted in addition to the system's roots (tests use a private CA).
    pub extra_roots: Vec<CertificateDer<'static>>,
}

impl std::fmt::Debug for FtpConfig {
    // Never prints the password.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FtpConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("security", &self.security)
            .field("passive", &self.passive)
            .field("verify_tls", &self.verify_tls)
            .finish_non_exhaustive()
    }
}

impl FtpConfig {
    /// `user` for messages; anonymous logins show as "anonymous".
    pub fn login_name(&self) -> &str {
        if self.username.trim().is_empty() {
            "anonymous"
        } else {
            self.username.trim()
        }
    }

    /// Host without IPv6 brackets.
    fn bare_host(&self) -> &str {
        self.host
            .trim()
            .trim_start_matches('[')
            .trim_end_matches(']')
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConnectError {
    /// The server refused the user name or password (530).
    #[error("the server refused the user name or password{}", .0.as_deref().map(|m| format!(": {m}")).unwrap_or_default())]
    Login(Option<String>),
    #[error("{0:#}")]
    Other(#[from] anyhow::Error),
}

fn response_text(r: &suppaftp::types::Response) -> String {
    let t = String::from_utf8_lossy(&r.body);
    let t = t.trim();
    // Drop the leading status code the body repeats.
    t.split_once(' ')
        .filter(|(c, _)| c.len() == 3 && c.chars().all(|c| c.is_ascii_digit()))
        .map(|(_, rest)| rest.trim())
        .unwrap_or(t)
        .to_string()
}

/// Readable text for an FTP error (TLS failures explained).
pub fn describe(e: &FtpError) -> String {
    match e {
        FtpError::SecureError(m) => tls::explain(m),
        FtpError::UnexpectedResponse(r) => {
            format!(
                "the server answered {} {}",
                r.status.code(),
                response_text(r)
            )
        }
        FtpError::ConnectionError(io) => format!("connection error: {io}"),
        other => other.to_string(),
    }
}

fn ftp_err(context: impl std::fmt::Display) -> impl FnOnce(FtpError) -> anyhow::Error {
    move |e| {
        let disconnected = matches!(&e, FtpError::ConnectionError(_))
            || matches!(&e, FtpError::UnexpectedResponse(r) if r.status.code() == 421);
        let err = anyhow!("{context}: {}", describe(&e));
        if disconnected {
            err.context(Disconnected)
        } else {
            err
        }
    }
}

/// Marker: the control connection is gone (reconnect may help).
#[derive(Debug)]
pub struct Disconnected;

impl std::fmt::Display for Disconnected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the server closed the connection")
    }
}

fn is_disconnect(e: &anyhow::Error) -> bool {
    e.downcast_ref::<Disconnected>().is_some()
}

async fn within<T>(
    limit: Duration,
    what: &str,
    fut: impl std::future::Future<Output = T>,
) -> anyhow::Result<T> {
    tokio::time::timeout(limit, fut)
        .await
        .map_err(|_| anyhow!("{what} timed out after {} s", limit.as_secs()))
}

/// Opens a connection and logs in.
pub async fn connect(cfg: &FtpConfig) -> Result<FtpConn, ConnectError> {
    let host = cfg.bare_host().to_string();
    if host.is_empty() {
        return Err(anyhow!("no host name").into());
    }
    let addr = within(
        cfg.timeout,
        "looking up the host",
        tokio::net::lookup_host((host.as_str(), cfg.port)),
    )
    .await?
    .with_context(|| format!("cannot resolve {host}"))?
    .next()
    .ok_or_else(|| anyhow!("{host} has no address"))?;
    let tcp = within(cfg.timeout, "connecting", TcpStream::connect(addr))
        .await?
        .with_context(|| format!("cannot connect to {addr}"))?;
    let _ = tcp.set_nodelay(true);

    let tls = || -> anyhow::Result<AsyncRustlsConnector> {
        let config = tls::client_config(cfg.verify_tls, &cfg.extra_roots)?;
        Ok(AsyncRustlsConnector::from(
            tokio_rustls::TlsConnector::from(config),
        ))
    };
    let mut stream = match cfg.security {
        Security::Implicit => within(
            cfg.timeout,
            "the TLS handshake",
            FtpStream::connect_secure_implicit_with_stream(tcp, tls()?, &host),
        )
        .await?
        .map_err(ftp_err("cannot start TLS"))?,
        Security::None | Security::Explicit => {
            let plain = within(
                cfg.timeout,
                "waiting for the server greeting",
                FtpStream::connect_with_stream(tcp),
            )
            .await?
            .map_err(ftp_err("the server did not greet"))?;
            if cfg.security == Security::Explicit {
                // AUTH TLS. Failure ends the connection: never fall back
                // to plain FTP.
                within(
                    cfg.timeout,
                    "the TLS handshake",
                    plain.into_secure(tls()?, &host),
                )
                .await?
                .map_err(|e| match &e {
                    FtpError::UnexpectedResponse(r) => anyhow!(
                        "the server does not offer explicit FTPS (AUTH TLS was answered {} {}); \
                         the connection was not continued without encryption",
                        r.status.code(),
                        response_text(r)
                    ),
                    _ => anyhow!(describe(&e)),
                })?
            } else {
                plain
            }
        }
    };

    let user = cfg.login_name().to_string();
    let anonymous = cfg.username.trim().is_empty();
    let pass: &str = if anonymous && cfg.password.is_empty() {
        "anonymous@"
    } else {
        cfg.password.as_str()
    };
    match within(cfg.timeout, "logging in", stream.login(user.as_str(), pass)).await? {
        Ok(()) => {}
        Err(FtpError::UnexpectedResponse(r)) if r.status == Status::NotLoggedIn => {
            return Err(ConnectError::Login(
                Some(response_text(&r)).filter(|t| !t.is_empty()),
            ));
        }
        Err(e) => return Err(anyhow!("login failed: {}", describe(&e)).into()),
    }
    stream
        .transfer_type(FileType::Binary)
        .await
        .map_err(ftp_err("cannot switch to binary mode"))?;
    // Ask for UTF-8 file names; servers that always use UTF-8 refuse.
    let _ = stream.opts("UTF8", Some("ON")).await;

    let stream = if cfg.passive {
        let mut s = stream;
        if addr.is_ipv6() {
            s.set_mode(Mode::ExtendedPassive);
        } else {
            // Servers behind NAT often announce a private address in their
            // PASV reply; connect to the control address instead.
            s.set_passive_nat_workaround(true);
        }
        s
    } else {
        stream.active_mode(cfg.timeout)
    };
    Ok(FtpConn {
        stream,
        mlsd: None,
        secure: cfg.security != Security::None,
    })
}

/// One logged-in control connection.
pub struct FtpConn {
    stream: FtpStream,
    /// Whether MLSD works on this server (unknown until tried).
    mlsd: Option<bool>,
    secure: bool,
}

/// Server reply codes that mean "command not implemented / not understood".
fn not_supported(e: &FtpError) -> bool {
    matches!(e, FtpError::UnexpectedResponse(r) if matches!(r.status.code(), 500 | 501 | 502 | 504))
}

fn entry_from(file: &File, perms: bool) -> Entry {
    let mode = |who: PosixPexQuery, shift: u32| -> u32 {
        (u32::from(file.can_read(who)) << 2
            | u32::from(file.can_write(who)) << 1
            | u32::from(file.can_execute(who)))
            << shift
    };
    let perms = perms.then(|| {
        mode(PosixPexQuery::Owner, 6)
            | mode(PosixPexQuery::Group, 3)
            | mode(PosixPexQuery::Others, 0)
    });
    let mtime = file
        .modified()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs() as i64)
        .filter(|s| *s > 0);
    Entry {
        name: file.name().to_string(),
        is_dir: file.is_directory(),
        is_link: file.is_symlink(),
        size: if file.is_directory() {
            0
        } else {
            file.size() as u64
        },
        mtime,
        perms,
        hidden: false,
    }
}

/// Parses one `LIST` line (Unix `ls -l` style, then DOS/IIS style).
pub fn parse_list_line(line: &str) -> Option<Entry> {
    if let Ok(f) = ListParser::parse_posix(line) {
        return Some(entry_from(&f, true));
    }
    ListParser::parse_dos(line)
        .ok()
        .map(|f| entry_from(&f, false))
}

/// Parses one `MLSD` line (RFC 3659).
pub fn parse_mlsd_line(line: &str) -> Option<Entry> {
    let f = ListParser::parse_mlsd(line).ok()?;
    let has_mode = line.to_ascii_lowercase().contains("unix.mode=");
    Some(entry_from(&f, has_mode))
}

impl FtpConn {
    pub fn is_secure(&self) -> bool {
        self.secure
    }

    pub async fn noop(&mut self) -> anyhow::Result<()> {
        self.stream
            .noop()
            .await
            .map_err(ftp_err("keepalive failed"))
    }

    pub async fn quit(mut self) {
        let _ = self.stream.quit().await;
    }

    async fn cwd(&mut self, path: &str) -> anyhow::Result<()> {
        self.stream
            .cwd(path)
            .await
            .map_err(ftp_err(format!("cannot open {path}")))
    }

    async fn pwd(&mut self) -> anyhow::Result<String> {
        self.stream
            .pwd()
            .await
            .map_err(ftp_err("cannot read the current folder"))
    }

    /// Absolute path of a folder (`.` or empty = the login folder).
    pub async fn canonical(&mut self, path: &str) -> anyhow::Result<String> {
        let p = path.trim();
        if !p.is_empty() && p != "." {
            self.cwd(p).await?;
        }
        let mut abs = self.pwd().await?;
        if abs.is_empty() {
            abs = "/".into();
        }
        Ok(abs)
    }

    /// Lists a folder. Links are followed one level to tell folders apart.
    pub async fn list(&mut self, dir: &str) -> anyhow::Result<Vec<Entry>> {
        self.cwd(dir).await?;
        let mut entries = None;
        if self.mlsd != Some(false) {
            match self.stream.mlsd(None).await {
                Ok(lines) => {
                    self.mlsd = Some(true);
                    entries = Some(lines.iter().filter_map(|l| parse_mlsd_line(l)).collect());
                }
                Err(e) if not_supported(&e) => self.mlsd = Some(false),
                Err(e) => return Err(ftp_err(format!("cannot list {dir}"))(e)),
            }
        }
        let mut entries: Vec<Entry> = match entries {
            Some(e) => e,
            None => self
                .stream
                .list(None)
                .await
                .map_err(ftp_err(format!("cannot list {dir}")))?
                .iter()
                .filter_map(|l| parse_list_line(l))
                .collect(),
        };
        entries.retain(|e| e.name != "." && e.name != ".." && !e.name.is_empty());
        for e in entries.iter_mut().filter(|e| e.is_link && !e.is_dir) {
            let target = remote_join(dir, &e.name);
            if self.stream.cwd(&target).await.is_ok() {
                e.is_dir = true;
                e.size = 0;
            }
        }
        Ok(entries)
    }

    /// `Some((is_dir, size))`, or `None` if nothing is at `path`.
    pub async fn stat(&mut self, path: &str) -> anyhow::Result<Option<(bool, u64)>> {
        match self.stream.cwd(path).await {
            Ok(()) => return Ok(Some((true, 0))),
            Err(e @ FtpError::ConnectionError(_)) => {
                return Err(ftp_err(format!("cannot read {path}"))(e))
            }
            Err(_) => {}
        }
        match self.stream.size(path).await {
            Ok(n) => return Ok(Some((false, n as u64))),
            Err(e @ FtpError::ConnectionError(_)) => {
                return Err(ftp_err(format!("cannot read {path}"))(e))
            }
            Err(_) => {}
        }
        // No SIZE support: look for the name in the parent listing.
        let parent = remote_parent(path);
        let name = remote_name(path).to_string();
        match self.list(&parent).await {
            Ok(list) => Ok(list
                .into_iter()
                .find(|e| e.name == name)
                .map(|e| (e.is_dir, e.size))),
            Err(e) if is_disconnect(&e) => Err(e),
            Err(_) => Ok(None),
        }
    }

    pub async fn mkdir(&mut self, path: &str) -> anyhow::Result<()> {
        self.stream
            .mkdir(path)
            .await
            .map_err(ftp_err(format!("cannot create {path}")))
    }

    pub async fn rename(&mut self, from: &str, to: &str) -> anyhow::Result<()> {
        self.stream
            .rename(from, to)
            .await
            .map_err(ftp_err(format!("cannot rename {from}")))
    }

    pub async fn remove_file(&mut self, path: &str) -> anyhow::Result<()> {
        self.stream
            .rm(path)
            .await
            .map_err(ftp_err(format!("cannot delete {path}")))
    }

    /// `SITE CHMOD`, which many (not all) Unix servers support.
    pub async fn chmod(&mut self, path: &str, mode: u32) -> anyhow::Result<()> {
        match self
            .stream
            .site(format!("CHMOD {:o} {path}", mode & 0o7777))
            .await
        {
            Ok(_) => Ok(()),
            Err(e) if not_supported(&e) => {
                bail!("this server does not support changing permissions (SITE CHMOD)")
            }
            Err(e) => Err(ftp_err(format!("cannot change permissions of {path}"))(e)),
        }
    }

    /// Deletes a file, or a folder and everything in it (links are deleted,
    /// never followed).
    pub async fn remove(&mut self, path: &str) -> anyhow::Result<()> {
        if self.stat(path).await?.is_none_or(|(dir, _)| !dir) {
            return self.remove_file(path).await;
        }
        let mut stack = vec![(path.to_string(), false)];
        while let Some((dir, visited)) = stack.pop() {
            if visited {
                self.stream
                    .rmdir(&dir)
                    .await
                    .map_err(ftp_err(format!("cannot delete {dir}")))?;
                continue;
            }
            stack.push((dir.clone(), true));
            for e in self.list(&dir).await? {
                let child = remote_join(&dir, &e.name);
                if e.is_dir && !e.is_link {
                    stack.push((child, false));
                } else {
                    self.remove_file(&child).await?;
                }
            }
        }
        // Leave the deleted folder so a later CWD does not point into it.
        let _ = self.stream.cwd(remote_parent(path)).await;
        Ok(())
    }

    /// Starts a download; read the stream, then call `finish` on it.
    pub async fn retr(
        &mut self,
        path: &str,
    ) -> anyhow::Result<suppaftp::tokio::TransferStream<suppaftp::tokio::AsyncRustlsStream>> {
        self.stream
            .retr_as_stream(path)
            .await
            .map_err(ftp_err(format!("cannot open {path}")))
    }

    /// Starts an upload; write the stream, then call `finish` on it.
    pub async fn stor(
        &mut self,
        path: &str,
    ) -> anyhow::Result<suppaftp::tokio::TransferStream<suppaftp::tokio::AsyncRustlsStream>> {
        self.stream
            .put_with_stream(path)
            .await
            .map_err(ftp_err(format!("cannot create {path}")))
    }
}

impl FtpConn {
    /// Starts a download at `offset` (`REST`), which not every server can.
    pub async fn retr_from(
        &mut self,
        path: &str,
        offset: u64,
    ) -> anyhow::Result<suppaftp::tokio::TransferStream<suppaftp::tokio::AsyncRustlsStream>> {
        self.stream
            .resume_transfer(usize::try_from(offset)?)
            .await
            .map_err(ftp_err(format!("cannot continue {path}")))?;
        self.retr(path).await
    }

    /// Starts an upload that is added to the end of the file.
    pub async fn append(
        &mut self,
        path: &str,
    ) -> anyhow::Result<suppaftp::tokio::TransferStream<suppaftp::tokio::AsyncRustlsStream>> {
        self.stream
            .append_with_stream(path)
            .await
            .map_err(ftp_err(format!("cannot continue {path}")))
    }

    /// Modification time in seconds since 1970, if the server tells it.
    pub async fn mtime(&mut self, path: &str) -> Option<i64> {
        let t = self.stream.mdtm(path).await.ok()?;
        let t = jiff::tz::TimeZone::UTC.to_timestamp(t).ok()?;
        Some(t.as_second())
    }

    /// Does the server still answer?
    pub async fn is_alive(&mut self) -> bool {
        !matches!(self.stream.noop().await, Err(FtpError::ConnectionError(_)))
    }
}

/// A tab's FTP access: settings plus a shared browse connection.
#[derive(Clone)]
pub struct FtpClient {
    inner: Arc<Inner>,
}

struct Inner {
    cfg: FtpConfig,
    conn: tokio::sync::Mutex<Option<FtpConn>>,
}

impl std::fmt::Debug for FtpClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("FtpClient").field(&self.inner.cfg).finish()
    }
}

/// Runs `$body` (an expression using `$c: &mut FtpConn`) on the browse
/// connection, reconnecting once if the server had dropped it.
macro_rules! on_conn {
    ($client:expr, |$c:ident| $body:expr) => {{
        let mut guard = $client.inner.conn.lock().await;
        let mut retried = false;
        loop {
            if guard.is_none() {
                *guard = Some(
                    connect(&$client.inner.cfg)
                        .await
                        .map_err(|e| anyhow!("reconnecting failed: {e}"))?,
                );
            }
            let $c = guard.as_mut().expect("connection present");
            match $body.await {
                Err(e) if !retried && is_disconnect(&e) => {
                    *guard = None;
                    retried = true;
                }
                other => break other,
            }
        }
    }};
}

impl FtpClient {
    /// Wraps an already logged-in connection.
    pub fn new(cfg: FtpConfig, conn: FtpConn) -> Self {
        Self {
            inner: Arc::new(Inner {
                cfg,
                conn: tokio::sync::Mutex::new(Some(conn)),
            }),
        }
    }

    /// Tells this client from others.
    pub(crate) fn id(&self) -> usize {
        Arc::as_ptr(&self.inner) as usize
    }

    pub fn config(&self) -> &FtpConfig {
        &self.inner.cfg
    }

    /// A new, separate connection (for a transfer).
    pub async fn open(&self) -> anyhow::Result<FtpConn> {
        connect(&self.inner.cfg)
            .await
            .map_err(|e| anyhow!("cannot open a transfer connection: {e}"))
    }

    pub async fn canonical(&self, path: &str) -> anyhow::Result<String> {
        on_conn!(self, |c| c.canonical(path))
    }

    pub async fn list(&self, dir: &str) -> anyhow::Result<Vec<Entry>> {
        on_conn!(self, |c| c.list(dir))
    }

    pub async fn mkdir(&self, path: &str) -> anyhow::Result<()> {
        on_conn!(self, |c| c.mkdir(path))
    }

    pub async fn rename(&self, from: &str, to: &str) -> anyhow::Result<()> {
        on_conn!(self, |c| c.rename(from, to))
    }

    pub async fn chmod(&self, path: &str, mode: u32) -> anyhow::Result<()> {
        on_conn!(self, |c| c.chmod(path, mode))
    }

    pub async fn remove(&self, path: &str) -> anyhow::Result<()> {
        on_conn!(self, |c| c.remove(path))
    }

    /// Keeps the browse connection alive. A dropped connection is forgotten
    /// and reopened by the next operation.
    pub async fn keepalive(&self) {
        let mut guard = self.inner.conn.lock().await;
        if let Some(c) = guard.as_mut() {
            if c.noop().await.is_err() {
                *guard = None;
            }
        }
    }

    /// Logs out of the browse connection.
    pub async fn close(&self) {
        if let Some(c) = self.inner.conn.lock().await.take() {
            c.quit().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_lines() {
        let e = parse_list_line("drwxr-xr-x    2 1000     1000         4096 Jan 10 12:00 docs")
            .unwrap();
        assert!(e.is_dir && !e.is_link);
        assert_eq!((e.name.as_str(), e.perms), ("docs", Some(0o755)));
        let e =
            parse_list_line("-rw-r-----    1 ftp      ftp          1234 Mar  3  2024 my file.txt")
                .unwrap();
        assert_eq!(
            (e.name.as_str(), e.size, e.perms),
            ("my file.txt", 1234, Some(0o640))
        );
        assert!(e.mtime.is_some());
        let e = parse_list_line(
            "lrwxrwxrwx    1 0        0               7 Jan 10 12:00 www -> var/www",
        )
        .unwrap();
        assert!(e.is_link);
        assert_eq!(e.name, "www");
        let e = parse_list_line("01-15-24  03:04PM       <DIR>          Reports").unwrap();
        assert!(e.is_dir);
        assert_eq!((e.name.as_str(), e.perms), ("Reports", None));
        let e = parse_list_line("01-15-24  03:04PM                 2048 data.bin").unwrap();
        assert_eq!((e.size, e.is_dir), (2048, false));
        assert!(parse_list_line("total 12").is_none());
    }

    #[test]
    fn mlsd_lines() {
        let e = parse_mlsd_line("type=file;size=42;modify=20240115150400;UNIX.mode=0644; notes.md")
            .unwrap();
        assert_eq!(
            (e.name.as_str(), e.size, e.perms),
            ("notes.md", 42, Some(0o644))
        );
        let e = parse_mlsd_line("type=dir;modify=20240115150400; src").unwrap();
        assert!(e.is_dir && e.perms.is_none());
    }

    #[test]
    fn config_debug_hides_password() {
        let cfg = FtpConfig {
            host: "h".into(),
            port: 21,
            username: "u".into(),
            password: Zeroizing::new("hunter2".into()),
            security: Security::Explicit,
            passive: true,
            verify_tls: true,
            timeout: Duration::from_secs(5),
            extra_roots: vec![],
        };
        assert!(!format!("{cfg:?}").contains("hunter2"));
    }
}
