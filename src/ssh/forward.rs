//! Port forwarding over a session's connection: local (`-L`), remote (`-R`)
//! and a SOCKS5 proxy (`-D`).
//!
//! Every forwarded connection is a channel of the same SSH connection the
//! shell uses. russh hands out received data through a short queue and stops
//! reading the *whole* connection while it is full, so a program that stops
//! reading (a paused video) would freeze the shell. [`pipe`] therefore keeps
//! what the program has not taken yet; a program that takes nothing for a
//! while loses its connection instead.

use super::client::ClientHandler;
use crate::core::forward::{join_host_port, ForwardKind, PortForward};
use crate::terminal::session::{ConnEvent, ConnSender};
use bytes::Bytes;
use russh::client::{ChannelOpenHandle, Handle, Msg};
use russh::{Channel, ChannelMsg, ChannelOpenFailure};
use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};
use tokio::sync::Notify;
use tokio::task::JoinSet;

/// Kept for a program that reads slower than the server sends.
const KEEP: usize = 16 * 1024 * 1024;
/// A program that takes nothing for this long while that much is waiting is
/// given up. Meanwhile the shell waits too.
const STALL: Duration = Duration::from_secs(10);
/// Time to reach the destination of a remote forwarding.
const REACH: Duration = Duration::from_secs(15);
/// Time a program has to say what it wants from the SOCKS proxy.
const SOCKS_GREETING: Duration = Duration::from_secs(30);

/// State of one rule, shown in the session's header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForwardState {
    Starting,
    Active,
    Failed(String),
}

/// Remote forwardings the server was asked for, by port. Channels for any
/// other port are refused.
#[derive(Clone, Default)]
pub struct Routes(Arc<Mutex<HashMap<u32, PortForward>>>);

impl Routes {
    fn set(&self, port: u16, f: Option<PortForward>) {
        if let Ok(mut m) = self.0.lock() {
            match f {
                Some(f) => m.insert(port.into(), f),
                None => m.remove(&port.into()),
            };
        }
    }

    fn get(&self, port: u32) -> Option<PortForward> {
        self.0.lock().ok()?.get(&port).cloned()
    }

    /// The server passes on a connection made to a forwarded port.
    pub fn accept(&self, channel: Channel<Msg>, port: u32, reply: ChannelOpenHandle) {
        let route = self.get(port);
        tokio::spawn(async move {
            let Some(f) = route else {
                tracing::warn!(
                    "the server offered a connection for port {port}, which was not asked for"
                );
                reply
                    .reject(ChannelOpenFailure::AdministrativelyProhibited)
                    .await;
                return;
            };
            let target = (f.host.trim().to_string(), f.port);
            match tokio::time::timeout(REACH, TcpStream::connect(target)).await {
                Ok(Ok(tcp)) => {
                    reply.accept().await;
                    finish(pipe(tcp, channel).await);
                }
                other => {
                    let why = match other {
                        Ok(Err(e)) => e.to_string(),
                        _ => "timed out".into(),
                    };
                    tracing::info!("port forwarding: {} not reached: {why}", f.target());
                    reply.reject(ChannelOpenFailure::ConnectFailed).await;
                }
            }
        });
    }
}

/// Where the rules that should run are sent. Dropping it closes all ports.
pub type Rules = UnboundedSender<Vec<PortForward>>;

/// The running forwardings of one connection.
struct Forwarder {
    handle: Arc<Handle<ClientHandler>>,
    routes: Routes,
    events: ConnSender,
    running: Vec<Running>,
}

struct Running {
    rule: PortForward,
    /// The listener and its connections, or the request to the server.
    task: JoinSet<()>,
}

/// Starts the task that opens and closes the ports. It runs on its own, so
/// waiting for the server never holds up the shell.
pub fn start(handle: Arc<Handle<ClientHandler>>, routes: Routes, events: ConnSender) -> Rules {
    let (tx, mut rx) = unbounded_channel::<Vec<PortForward>>();
    tokio::spawn(async move {
        let mut forwarder = Forwarder {
            handle,
            routes,
            events,
            running: Vec::new(),
        };
        while let Some(rules) = rx.recv().await {
            forwarder.apply(&rules).await;
        }
    });
    tx
}

impl Forwarder {
    /// Makes the enabled rules of `rules` run and stops all others. Rules
    /// that did not change keep their connections.
    async fn apply(&mut self, rules: &[PortForward]) {
        let wanted: Vec<&PortForward> = rules
            .iter()
            .filter(|f| f.enabled && f.problem().is_none())
            .collect();
        let mut kept = Vec::new();
        for r in std::mem::take(&mut self.running) {
            if wanted.contains(&&r.rule) {
                kept.push(r);
            } else {
                self.stop(r).await;
            }
        }
        self.running = kept;
        for f in wanted {
            if !self.running.iter().any(|r| r.rule == *f) {
                let task = self.start(f.clone());
                self.running.push(Running {
                    rule: f.clone(),
                    task,
                });
            }
        }
    }

    async fn stop(&self, mut r: Running) {
        // Waits until the port is free, so another rule can use it.
        r.task.shutdown().await;
        if r.rule.kind == ForwardKind::Remote {
            self.routes.set(r.rule.listen_port, None);
            let cancel = self
                .handle
                .cancel_tcpip_forward(r.rule.bind_address(), r.rule.listen_port.into());
            let _ = tokio::time::timeout(Duration::from_secs(5), cancel).await;
        }
    }

    fn start(&self, f: PortForward) -> JoinSet<()> {
        let mut task = JoinSet::new();
        let (handle, events, routes) = (
            self.handle.clone(),
            self.events.clone(),
            self.routes.clone(),
        );
        task.spawn(async move {
            let report = |s| events.send(ConnEvent::Forward(f.clone(), s));
            let failed = |e: String| {
                tracing::info!("port forwarding {}: {e}", f.listen());
                report(ForwardState::Failed(e));
            };
            if f.kind == ForwardKind::Remote {
                routes.set(f.listen_port, Some(f.clone()));
                match handle
                    .tcpip_forward(f.bind_address(), f.listen_port.into())
                    .await
                {
                    Ok(_) => report(ForwardState::Active),
                    Err(russh::Error::RequestDenied) => {
                        routes.set(f.listen_port, None);
                        failed("the server refused (port in use or forwarding not allowed)".into())
                    }
                    Err(e) => {
                        routes.set(f.listen_port, None);
                        failed(e.to_string())
                    }
                }
                return;
            }
            match TcpListener::bind((f.bind_address(), f.listen_port)).await {
                Ok(l) => {
                    report(ForwardState::Active);
                    listen(l, &handle, &f).await;
                }
                Err(e) => failed(bind_error(&e)),
            }
        });
        task
    }
}

fn bind_error(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::AddrInUse => "the port is already in use on this computer".into(),
        io::ErrorKind::PermissionDenied => {
            "this computer does not allow opening the port (ports below 1024 may need more rights)"
                .into()
        }
        io::ErrorKind::AddrNotAvailable => "this computer does not have that address".into(),
        _ => e.to_string(),
    }
}

/// Takes connections until the task is dropped, which closes them.
async fn listen(listener: TcpListener, handle: &Arc<Handle<ClientHandler>>, f: &PortForward) {
    let mut open = JoinSet::new();
    loop {
        tokio::select! {
            c = listener.accept() => match c {
                Ok((tcp, peer)) => {
                    let (handle, f) = (handle.clone(), f.clone());
                    open.spawn(async move {
                        finish(serve(tcp, peer, &handle, &f).await);
                    });
                }
                Err(e) => {
                    // Such as too many open files; do not spin.
                    tracing::warn!("port forwarding: {e}");
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            },
            Some(_) = open.join_next() => {}
        }
    }
}

fn finish(r: io::Result<()>) {
    if let Err(e) = r {
        tracing::debug!("forwarded connection ended: {e}");
    }
}

async fn serve(
    mut tcp: TcpStream,
    peer: std::net::SocketAddr,
    handle: &Handle<ClientHandler>,
    f: &PortForward,
) -> io::Result<()> {
    let _ = tcp.set_nodelay(true);
    let socks = f.kind == ForwardKind::Dynamic;
    let (host, port) = if socks {
        tokio::time::timeout(SOCKS_GREETING, socks_request(&mut tcp))
            .await
            .map_err(|_| io::ErrorKind::TimedOut)??
    } else {
        (f.host.trim().to_string(), f.port)
    };
    let opened = handle
        .channel_open_direct_tcpip(
            host.clone(),
            port.into(),
            peer.ip().to_string(),
            peer.port().into(),
        )
        .await;
    match opened {
        Ok(channel) => {
            if socks {
                socks_reply(&mut tcp, 0).await?;
            }
            pipe(tcp, channel).await
        }
        Err(e) => {
            tracing::info!(
                "port forwarding: the server did not reach {}: {e}",
                join_host_port(&host, port)
            );
            if socks {
                let code = match e {
                    russh::Error::ChannelOpenFailure(
                        ChannelOpenFailure::AdministrativelyProhibited,
                    ) => 2,
                    _ => 5,
                };
                socks_reply(&mut tcp, code).await?;
            }
            Ok(())
        }
    }
}

// ----- SOCKS5 (RFC 1928, no authentication, CONNECT only) -----------------------

async fn socks_reply(tcp: &mut TcpStream, code: u8) -> io::Result<()> {
    tcp.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0]).await
}

/// Reads the greeting and the request; answers what is not supported.
async fn socks_request(tcp: &mut TcpStream) -> io::Result<(String, u16)> {
    let bad = |m: &str| io::Error::new(io::ErrorKind::InvalidData, m.to_string());
    let mut head = [0u8; 2];
    tcp.read_exact(&mut head).await?;
    if head[0] != 5 {
        return Err(bad("not a SOCKS5 client"));
    }
    let mut methods = vec![0u8; head[1].into()];
    tcp.read_exact(&mut methods).await?;
    if !methods.contains(&0) {
        tcp.write_all(&[5, 0xff]).await?;
        return Err(bad("the client insists on a SOCKS password"));
    }
    tcp.write_all(&[5, 0]).await?;
    let mut req = [0u8; 4];
    tcp.read_exact(&mut req).await?;
    let host = match req[3] {
        1 => {
            let mut a = [0u8; 4];
            tcp.read_exact(&mut a).await?;
            std::net::Ipv4Addr::from(a).to_string()
        }
        4 => {
            let mut a = [0u8; 16];
            tcp.read_exact(&mut a).await?;
            std::net::Ipv6Addr::from(a).to_string()
        }
        3 => {
            let mut name = vec![0u8; tcp.read_u8().await?.into()];
            tcp.read_exact(&mut name).await?;
            String::from_utf8(name).map_err(|_| bad("the host name is not text"))?
        }
        _ => {
            socks_reply(tcp, 8).await?;
            return Err(bad("unknown address type"));
        }
    };
    let port = tcp.read_u16().await?;
    if req[1] != 1 {
        socks_reply(tcp, 7).await?;
        return Err(bad("only CONNECT is supported"));
    }
    Ok((host, port))
}

// ----- copying -------------------------------------------------------------------

/// Bytes received for a program that has not taken them yet.
#[derive(Default)]
struct Waiting {
    bytes: AtomicUsize,
    taken: Notify,
}

impl Waiting {
    /// Waits while too much is kept. Fails if nothing is taken for `stall`.
    async fn room(&self, keep: usize, stall: Duration) -> io::Result<()> {
        loop {
            // Created before the check, so no change is missed.
            let taken = self.taken.notified();
            if self.bytes.load(Ordering::Acquire) <= keep {
                return Ok(());
            }
            tokio::time::timeout(stall, taken).await.map_err(|_| {
                io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the program stopped reading; its connection was closed",
                )
            })?;
        }
    }
}

/// Copies both ways between a program and a channel until both are done.
async fn pipe(tcp: TcpStream, channel: Channel<Msg>) -> io::Result<()> {
    let (from_program, mut to_program) = tcp.into_split();
    let (mut from_server, to_server) = channel.split();
    let (queue, mut queued) = unbounded_channel::<Bytes>();
    let waiting = Waiting::default();

    let receive = async {
        let mut queue = Some(queue);
        loop {
            match from_server.wait().await {
                Some(ChannelMsg::Data { data }) => {
                    if let Some(q) = &queue {
                        waiting.bytes.fetch_add(data.len(), Ordering::AcqRel);
                        let _ = q.send(data);
                        waiting.room(KEEP, STALL).await?;
                    }
                }
                // Nothing more will come, but the program may still send.
                Some(ChannelMsg::Eof) => queue = None,
                Some(ChannelMsg::Close) | None => return Ok::<(), io::Error>(()),
                Some(_) => {}
            }
        }
    };
    let deliver = async {
        while let Some(b) = queued.recv().await {
            // In pieces, so slow progress is seen as progress.
            for part in b.chunks(16 * 1024) {
                to_program.write_all(part).await?;
                waiting.bytes.fetch_sub(part.len(), Ordering::AcqRel);
                waiting.taken.notify_waiters();
            }
        }
        to_program.shutdown().await
    };
    let send = async {
        let mut reader = BufReader::with_capacity(32 * 1024, from_program);
        let mut writer = Box::pin(to_server.make_writer());
        tokio::io::copy_buf(&mut reader, &mut writer).await?;
        // The program is done sending; answers may still come.
        writer.shutdown().await?;
        std::future::pending::<io::Result<()>>().await
    };
    let result = tokio::select! {
        r = async { tokio::try_join!(receive, deliver) } => r.map(|_| ()),
        r = send => r,
    };
    let _ = to_server.close().await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_program_that_stops_reading_is_given_up() {
        let w = Arc::new(Waiting::default());
        w.bytes.store(100, Ordering::Release);
        assert!(w.room(100, Duration::from_millis(20)).await.is_ok());
        assert!(w.room(50, Duration::from_millis(20)).await.is_err());
        // Any progress starts the time again.
        let slow = w.clone();
        tokio::spawn(async move {
            for _ in 0..6 {
                tokio::time::sleep(Duration::from_millis(50)).await;
                slow.bytes.fetch_sub(10, Ordering::AcqRel);
                slow.taken.notify_waiters();
            }
        });
        assert!(w.room(50, Duration::from_millis(200)).await.is_ok());
    }

    #[tokio::test]
    async fn socks_requests_are_understood() {
        async fn ask(bytes: &[u8]) -> (io::Result<(String, u16)>, Vec<u8>) {
            let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut c = TcpStream::connect(l.local_addr().unwrap()).await.unwrap();
            let (mut s, _) = l.accept().await.unwrap();
            c.write_all(bytes).await.unwrap();
            c.shutdown().await.unwrap();
            let r = socks_request(&mut s).await;
            drop(s);
            let mut answer = Vec::new();
            let _ = c.read_to_end(&mut answer).await;
            (r, answer)
        }
        let (r, _) = ask(b"\x05\x01\x00\x05\x01\x00\x03\x04host\x01\xbb").await;
        assert_eq!(r.unwrap(), ("host".into(), 443));
        let (r, _) = ask(b"\x05\x02\x02\x00\x05\x01\x00\x01\x0a\x00\x00\x05\x00\x50").await;
        assert_eq!(r.unwrap(), ("10.0.0.5".into(), 80));
        // BIND, a password-only client, SOCKS4, a cut-off request.
        let (r, a) = ask(b"\x05\x01\x00\x05\x02\x00\x01\x0a\x00\x00\x05\x00\x50").await;
        assert!(r.is_err());
        assert_eq!(&a[..4], [5, 0, 5, 7]);
        let (r, a) = ask(b"\x05\x01\x02").await;
        assert!(r.is_err());
        assert_eq!(a, [5, 0xff]);
        assert!(ask(b"\x04\x01").await.0.is_err());
        assert!(ask(b"\x05\x01\x00\x05\x01").await.0.is_err());
    }
}
