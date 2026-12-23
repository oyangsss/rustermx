//! A small SSH server for trying RustermX by hand without a real server.
//!
//! ```text
//! cargo run --example dev_ssh_server            # listens on 127.0.0.1:2222
//! ```
//!
//! Log in as `tester` with the password `secret` (or the test key in
//! `tests/fixtures/client_ed25519`). The "shell" is a tiny demo program: type
//! `help` for commands that exercise colours, Unicode, scrollback, the
//! alternate screen, resize and mouse reporting.
//!
//! SFTP serves a folder (default: `rustermx-dev-sftp` in the temp folder,
//! seeded with demo files; or `cargo run --example dev_ssh_server -- 2222 <folder>`).
//!
//! The host key and credentials are throwaway test fixtures. Only listen on
//! loopback; this is not a real shell and must never be exposed.

use russh::server::{self, Auth, Msg, Server as _, Session};
use russh::{Channel, ChannelId, MethodKind, MethodSet};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

#[path = "../tests/support/sftp_server.rs"]
mod sftp_server;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

#[derive(Default)]
struct Shell {
    line: String,
    cols: u32,
    rows: u32,
    /// Full-screen demo active (alternate screen).
    fullscreen: bool,
    last_input: String,
}

#[derive(Default)]
struct DevServer {
    shells: HashMap<ChannelId, Shell>,
    channels: HashMap<ChannelId, Channel<Msg>>,
    /// Folder served over SFTP.
    sftp_root: PathBuf,
    modes: Arc<std::sync::Mutex<HashMap<PathBuf, u32>>>,
    /// Ports opened for remote forwardings.
    listeners: HashMap<u32, Listening>,
}

/// Accepts connections until dropped.
struct Listening(tokio::task::AbortHandle);

impl Drop for Listening {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl server::Server for DevServer {
    type Handler = Self;
    fn new_client(&mut self, peer: Option<SocketAddr>) -> Self {
        println!("client connected: {peer:?}");
        Self {
            sftp_root: self.sftp_root.clone(),
            modes: self.modes.clone(),
            ..Default::default()
        }
    }
}

const PROMPT: &str = "\x1b[1;32mtester@dev\x1b[0m:\x1b[1;34m~\x1b[0m$ ";

const HELP: &str = "\
Commands:\r
  help      this text\r
  colors    16 / 256 / truecolor palettes and text styles\r
  unicode   wide characters, emoji, combining marks, box drawing\r
  seq N     print N numbered lines (scrollback test)\r
  tick N    print a line every second, N times (output while away)\r
  flood S   print lines as fast as possible for S seconds (like `yes`)\r
  bracketed on|off  bracketed paste mode (as bash and zsh turn it on)\r
  size      show the terminal size\r
  top       full-screen demo (alternate screen, resize, mouse); q to quit\r
  exit      end the session (Ctrl+D works too)\r
";

fn colors() -> String {
    let mut s = String::from("16 colours:\r\n");
    for i in 0..16 {
        s.push_str(&format!("\x1b[48;5;{i}m  {i:>2}  \x1b[0m"));
        if i == 7 {
            s.push_str("\r\n");
        }
    }
    s.push_str("\r\n256 colours:\r\n");
    for row in 0..6 {
        for i in 0..36 {
            let c = 16 + row * 36 + i;
            s.push_str(&format!("\x1b[48;5;{c}m  "));
        }
        s.push_str("\x1b[0m\r\n");
    }
    for c in 232..256 {
        s.push_str(&format!("\x1b[48;5;{c}m   "));
    }
    s.push_str("\x1b[0m\r\ntruecolor:\r\n");
    for i in 0..72 {
        let r = (255 * i / 71) as u8;
        let g = (255 - 255 * i / 71) as u8;
        s.push_str(&format!("\x1b[48;2;{r};{g};160m "));
    }
    s.push_str("\x1b[0m\r\n");
    s.push_str(
        "styles: \x1b[1mbold\x1b[0m \x1b[2mdim\x1b[0m \x1b[3mitalic\x1b[0m \
         \x1b[4munderline\x1b[0m \x1b[9mstrike\x1b[0m \x1b[7minverse\x1b[0m \
         \x1b[1;31mbold red\x1b[0m \x1b[38;2;255;128;0mtruecolor fg\x1b[0m\r\n",
    );
    s
}

fn unicode() -> String {
    "wide:     日本語のテキスト 中文 한국어\r\n\
     emoji:    🙂 🚀 ✅\r\n\
     combine:  e\u{301} a\u{308} n\u{303}\r\n\
     box:      ┌──┬──┐ ╔══╗ ░▒▓█\r\n\
     \x20         └──┴──┘ ╚══╝\r\n"
        .into()
}

fn draw_fullscreen(sh: &Shell) -> String {
    let (w, h) = (sh.cols.max(10) as usize, sh.rows.max(4) as usize);
    let mut s = String::from("\x1b[H\x1b[2J\x1b[44;97m");
    let title = format!(" RustermX dev server — full-screen demo  {w}x{h} ");
    s.push_str(&format!("{title:<w$}", w = w));
    s.push_str("\x1b[0m");
    // Frame
    s.push_str(&format!("\x1b[2;1H┌{}┐", "─".repeat(w - 2)));
    for row in 3..h {
        s.push_str(&format!("\x1b[{row};1H│\x1b[{row};{w}H│"));
    }
    s.push_str(&format!("\x1b[{h};1H└{}┘", "─".repeat(w - 2)));
    s.push_str("\x1b[4;4HResize the window: this screen is redrawn at the new size.");
    s.push_str("\x1b[5;4HClick, drag or scroll: mouse reports appear below.");
    s.push_str("\x1b[6;4HPress \x1b[1mq\x1b[0m to return to the shell.");
    s.push_str(&format!(
        "\x1b[8;4HLast input: \x1b[33m{}\x1b[0m",
        sh.last_input.escape_debug()
    ));
    s
}

impl DevServer {
    fn handle_line(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), russh::Error> {
        let Some(sh) = self.shells.get_mut(&channel) else {
            return Ok(());
        };
        let line = std::mem::take(&mut sh.line);
        let mut parts = line.split_whitespace();
        let out = match parts.next() {
            None => String::new(),
            Some("help") => HELP.into(),
            Some("colors") => colors(),
            Some("unicode") => unicode(),
            Some("size") => format!("{} columns x {} rows\r\n", sh.cols, sh.rows),
            Some("seq") => {
                let n: usize = parts.next().and_then(|n| n.parse().ok()).unwrap_or(100);
                (1..=n.min(100_000))
                    .map(|i| format!("line {i}\r\n"))
                    .collect()
            }
            Some("tick") => {
                let n: u32 = parts
                    .next()
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(10)
                    .min(3600);
                let handle = session.handle();
                tokio::spawn(async move {
                    for i in 1..=n {
                        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                        let line = format!("tick {i}/{n}\r\n").into_bytes();
                        if handle.data(channel, line).await.is_err() {
                            return;
                        }
                    }
                    let _ = handle.data(channel, PROMPT.as_bytes().to_vec()).await;
                });
                session.data(
                    channel,
                    format!("printing {n} lines, one a second\r\n").into_bytes(),
                )?;
                return Ok(());
            }
            Some("flood") => {
                let secs: u64 = parts
                    .next()
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(10)
                    .min(600);
                let handle = session.handle();
                tokio::spawn(async move {
                    let end = std::time::Instant::now() + std::time::Duration::from_secs(secs);
                    let mut i: u64 = 0;
                    while std::time::Instant::now() < end {
                        let mut chunk = String::with_capacity(16 * 1024);
                        while chunk.len() < 16 * 1024 {
                            i += 1;
                            chunk.push_str(&format!(
                                "y \x1b[3{}m{i:>10}\x1b[0m yes yes yes yes yes yes yes yes\r\n",
                                i % 8
                            ));
                        }
                        if handle.data(channel, chunk.into_bytes()).await.is_err() {
                            return;
                        }
                    }
                    let _ = handle
                        .data(channel, format!("\r\n{i} lines\r\n{PROMPT}").into_bytes())
                        .await;
                });
                return Ok(());
            }
            Some("bracketed") => {
                let on = parts.next() != Some("off");
                let mode = if on { "\x1b[?2004h" } else { "\x1b[?2004l" };
                format!(
                    "{mode}bracketed paste {}\r\n",
                    if on { "on" } else { "off" }
                )
            }
            Some("top") => {
                sh.fullscreen = true;
                // Alternate screen, hide cursor, SGR mouse with drag reporting.
                let mut s = String::from("\x1b[?1049h\x1b[?25l\x1b[?1002h\x1b[?1006h");
                s.push_str(&draw_fullscreen(sh));
                session.data(channel, s.into_bytes())?;
                return Ok(());
            }
            Some("exit") => {
                session.data(channel, b"logout\r\n".to_vec())?;
                session.exit_status_request(channel, 0)?;
                session.eof(channel)?;
                session.close(channel)?;
                return Ok(());
            }
            Some(cmd) => format!("{cmd}: command not found (try help)\r\n"),
        };
        session.data(channel, format!("{out}{PROMPT}").into_bytes())?;
        Ok(())
    }
}

impl server::Handler for DevServer {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        Ok(if user == "tester" && password == "secret" {
            Auth::Accept
        } else {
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
        key: server::VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        let allowed = ["client_ed25519.pub", "client_enc_ed25519.pub"]
            .iter()
            .filter_map(|f| russh::keys::load_public_key(fixture(f)).ok())
            .any(|k| k.key_data() == key.public_key.key_data());
        Ok(if user == "tester" && allowed {
            Auth::Accept
        } else {
            Auth::reject()
        })
    }

    /// Local and dynamic forwardings, to this computer only.
    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        port: u32,
        _from: &str,
        _from_port: u32,
        reply: server::ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        let local = matches!(host, "localhost" | "127.0.0.1");
        let target = format!("127.0.0.1:{port}");
        match tokio::net::TcpStream::connect(&target).await {
            Ok(mut tcp) if local => {
                println!("forwarding to {target}");
                reply.accept().await;
                tokio::spawn(async move {
                    let mut stream = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut stream, &mut tcp).await;
                });
            }
            _ => reply.reject(russh::ChannelOpenFailure::ConnectFailed).await,
        }
        Ok(())
    }

    /// Remote forwardings, on the loopback address whatever was asked for.
    async fn tcpip_forward(
        &mut self,
        address: &str,
        port: &mut u32,
        session: &mut Session,
    ) -> Result<bool, Self::Error> {
        let (address, port, handle) = (address.to_string(), *port, session.handle());
        let Ok(listener) = tokio::net::TcpListener::bind(("127.0.0.1", port as u16)).await else {
            return Ok(false);
        };
        println!("listening on {port} for the client");
        let task = tokio::spawn(async move {
            while let Ok((mut tcp, peer)) = listener.accept().await {
                let (address, handle) = (address.clone(), handle.clone());
                tokio::spawn(async move {
                    let (ip, from) = (peer.ip().to_string(), peer.port().into());
                    if let Ok(c) = handle
                        .channel_open_forwarded_tcpip(address, port, ip, from)
                        .await
                    {
                        let mut stream = c.into_stream();
                        let _ = tokio::io::copy_bidirectional(&mut stream, &mut tcp).await;
                    }
                });
            }
        });
        self.listeners.insert(port, Listening(task.abort_handle()));
        Ok(true)
    }

    async fn cancel_tcpip_forward(
        &mut self,
        _address: &str,
        port: u32,
        _session: &mut Session,
    ) -> Result<bool, Self::Error> {
        Ok(self.listeners.remove(&port).is_some())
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
        match (name, self.channels.remove(&channel_id)) {
            ("sftp", Some(channel)) => {
                println!("sftp session started");
                session.channel_success(channel_id)?;
                let handler = sftp_server::FsSftp::new(self.sftp_root.clone(), self.modes.clone());
                tokio::spawn(russh_sftp::server::run(channel.into_stream(), handler));
            }
            _ => session.channel_failure(channel_id)?,
        }
        Ok(())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        term: &str,
        cols: u32,
        rows: u32,
        _pw: u32,
        _ph: u32,
        _modes: &[(russh::Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        println!("pty: {term} {cols}x{rows}");
        let sh = self.shells.entry(channel).or_default();
        sh.cols = cols;
        sh.rows = rows;
        session.channel_success(channel)?;
        Ok(())
    }

    async fn window_change_request(
        &mut self,
        channel: ChannelId,
        cols: u32,
        rows: u32,
        _pw: u32,
        _ph: u32,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if let Some(sh) = self.shells.get_mut(&channel) {
            sh.cols = cols;
            sh.rows = rows;
            if sh.fullscreen {
                let s = draw_fullscreen(sh);
                session.data(channel, s.into_bytes())?;
            }
        }
        Ok(())
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        // Input arrives in `data`. A channel that is kept but not read would
        // stop the connection after 100 packets.
        self.channels.remove(&channel);
        session.channel_success(channel)?;
        self.shells.entry(channel).or_default();
        let hello = format!(
            "Welcome to the RustermX development server (not a real shell).\r\n\
             Type \x1b[1mhelp\x1b[0m for demo commands.\r\n\r\n{PROMPT}"
        );
        session.data(channel, hello.into_bytes())?;
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let Some(sh) = self.shells.get_mut(&channel) else {
            return Ok(());
        };
        if sh.fullscreen {
            if data == b"q" {
                sh.fullscreen = false;
                let s = format!("\x1b[?1002l\x1b[?1006l\x1b[?25h\x1b[?1049l{PROMPT}");
                session.data(channel, s.into_bytes())?;
            } else {
                sh.last_input = String::from_utf8_lossy(data).into_owned();
                let s = draw_fullscreen(sh);
                session.data(channel, s.into_bytes())?;
            }
            return Ok(());
        }
        let mut echo = String::new();
        let text = String::from_utf8_lossy(data).into_owned();
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\r' | '\n' => {
                    echo.push_str("\r\n");
                    session.data(channel, std::mem::take(&mut echo).into_bytes())?;
                    self.handle_line(channel, session)?;
                    if !self.shells.contains_key(&channel) {
                        return Ok(());
                    }
                }
                '\x03' => {
                    if let Some(sh) = self.shells.get_mut(&channel) {
                        sh.line.clear();
                    }
                    echo.push_str(&format!("^C\r\n{PROMPT}"));
                }
                '\x04' => {
                    session.exit_status_request(channel, 0)?;
                    session.eof(channel)?;
                    session.close(channel)?;
                    return Ok(());
                }
                '\x7f' | '\x08' => {
                    if let Some(sh) = self.shells.get_mut(&channel) {
                        if sh.line.pop().is_some() {
                            echo.push_str("\x08 \x08");
                        }
                    }
                }
                '\x1b' => {
                    // Swallow escape sequences (arrow keys etc.).
                    if chars.peek() == Some(&'[') || chars.peek() == Some(&'O') {
                        chars.next();
                        while let Some(&n) = chars.peek() {
                            chars.next();
                            if n.is_ascii_alphabetic() || n == '~' {
                                break;
                            }
                        }
                    }
                }
                c if !c.is_control() => {
                    if let Some(sh) = self.shells.get_mut(&channel) {
                        sh.line.push(c);
                    }
                    echo.push(c);
                }
                _ => {}
            }
        }
        if !echo.is_empty() {
            session.data(channel, echo.into_bytes())?;
        }
        Ok(())
    }

    async fn channel_close(
        &mut self,
        channel: ChannelId,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.shells.remove(&channel);
        Ok(())
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let port: u16 = std::env::args()
        .nth(1)
        .and_then(|p| p.parse().ok())
        .unwrap_or(2222);
    let key = russh::keys::load_secret_key(fixture("host_ed25519"), None)?;
    let config = Arc::new(server::Config {
        keys: vec![key],
        auth_rejection_time: Duration::from_millis(300),
        auth_rejection_time_initial: Some(Duration::ZERO),
        inactivity_timeout: Some(Duration::from_secs(3600)),
        ..Default::default()
    });
    let addr = format!("127.0.0.1:{port}");
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    let sftp_root = std::env::args()
        .nth(2)
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("rustermx-dev-sftp"));
    seed_sftp_root(&sftp_root)?;
    println!("RustermX dev SSH server on {addr} — user tester, password secret");
    println!("SFTP serves {}", sftp_root.display());
    DevServer {
        sftp_root,
        ..Default::default()
    }
    .run_on_socket(config, &listener)
    .await?;
    Ok(())
}

/// Creates the SFTP folder with a few demo files the first time.
fn seed_sftp_root(root: &std::path::Path) -> anyhow::Result<()> {
    if root.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(root.join("projects/demo/src"))?;
    std::fs::create_dir_all(root.join("logs"))?;
    std::fs::write(
        root.join("README.txt"),
        "Files served by the RustermX dev server.\n",
    )?;
    std::fs::write(root.join(".profile"), "# hidden file\n")?;
    std::fs::write(
        root.join("projects/demo/src/main.rs"),
        "fn main() {\n    println!(\"hello\");\n}\n",
    )?;
    let log: String = (1..=20000)
        .map(|i| format!("line {i}: all good\n"))
        .collect();
    std::fs::write(root.join("logs/app.log"), log)?;
    Ok(())
}
