//! Outbound proxies for SSH connections: SOCKS5 (RFC 1928/1929) and HTTP
//! `CONNECT`. Both return a plain TCP stream already tunnelled to the target,
//! on which the SSH handshake then runs end to end (the proxy never sees
//! decrypted traffic).

use crate::core::session::{ProxyConfig, ProxyKind};
use std::io;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// Largest HTTP proxy response header accepted.
const MAX_HTTP_HEADER: usize = 8 * 1024;

fn err(msg: impl Into<String>) -> io::Error {
    io::Error::other(msg.into())
}

/// Windows gives a connection up after about 20 seconds without an answer,
/// Linux after some 15 minutes. This makes Windows wait as long, so a short
/// network failure passes unnoticed.
#[cfg(windows)]
fn be_patient(stream: &TcpStream) {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{setsockopt, IPPROTO_TCP, TCP_MAXRT};
    let seconds: u32 = 15 * 60;
    // SAFETY: the socket is open, and the pointer and length describe `seconds`.
    let r = unsafe {
        setsockopt(
            stream.as_raw_socket() as usize,
            IPPROTO_TCP,
            TCP_MAXRT,
            (&raw const seconds).cast(),
            std::mem::size_of::<u32>() as i32,
        )
    };
    if r != 0 {
        tracing::debug!("TCP_MAXRT: {}", io::Error::last_os_error());
    }
}

#[cfg(not(windows))]
fn be_patient(_: &TcpStream) {}

/// Opens a TCP connection to `host:port`, through `proxy` if one is set.
/// `password` is the proxy password (only used when a username is set).
pub async fn connect(
    proxy: &ProxyConfig,
    password: Option<&str>,
    host: &str,
    port: u16,
) -> io::Result<TcpStream> {
    let stream = match proxy.kind {
        ProxyKind::None => TcpStream::connect((host, port)).await?,
        ProxyKind::Socks5 | ProxyKind::Http => {
            let mut s = TcpStream::connect((proxy.host.as_str(), proxy.port)).await?;
            let user = (!proxy.username.is_empty()).then_some(proxy.username.as_str());
            let creds = user.map(|u| (u, password.unwrap_or("")));
            if proxy.kind == ProxyKind::Socks5 {
                socks5_handshake(&mut s, creds, host, port).await?;
            } else {
                http_connect(&mut s, creds, host, port).await?;
            }
            s
        }
    };
    let _ = stream.set_nodelay(true);
    be_patient(&stream);
    Ok(stream)
}

pub async fn socks5_handshake<S>(
    s: &mut S,
    creds: Option<(&str, &str)>,
    host: &str,
    port: u16,
) -> io::Result<()>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    if host.len() > 255 {
        return Err(err("host name too long for SOCKS5"));
    }
    // Greeting: offer user/password only when we have a username.
    if creds.is_some() {
        s.write_all(&[5, 2, 0x00, 0x02]).await?;
    } else {
        s.write_all(&[5, 1, 0x00]).await?;
    }
    let mut reply = [0u8; 2];
    s.read_exact(&mut reply).await?;
    if reply[0] != 5 {
        return Err(err("proxy is not a SOCKS5 server"));
    }
    match (reply[1], creds) {
        (0x00, _) => {}
        (0x02, Some((user, pass))) => {
            if user.len() > 255 || pass.len() > 255 {
                return Err(err("SOCKS5 user name or password too long"));
            }
            let mut msg = vec![1, user.len() as u8];
            msg.extend_from_slice(user.as_bytes());
            msg.push(pass.len() as u8);
            msg.extend_from_slice(pass.as_bytes());
            s.write_all(&msg).await?;
            zeroize::Zeroize::zeroize(&mut msg);
            let mut r = [0u8; 2];
            s.read_exact(&mut r).await?;
            if r[1] != 0 {
                return Err(err("SOCKS5 proxy rejected the user name or password"));
            }
        }
        (0x02, None) => return Err(err("SOCKS5 proxy requires a user name and password")),
        _ => {
            return Err(err(
                "SOCKS5 proxy offered no acceptable authentication method",
            ))
        }
    }
    // CONNECT with a domain name; the proxy resolves it.
    let mut msg = vec![5, 1, 0, 3, host.len() as u8];
    msg.extend_from_slice(host.as_bytes());
    msg.extend_from_slice(&port.to_be_bytes());
    s.write_all(&msg).await?;
    let mut head = [0u8; 4];
    s.read_exact(&mut head).await?;
    if head[1] != 0 {
        return Err(err(format!(
            "SOCKS5 proxy could not connect: {}",
            socks5_reply_text(head[1])
        )));
    }
    let skip = match head[3] {
        1 => 4,
        4 => 16,
        3 => {
            let mut l = [0u8; 1];
            s.read_exact(&mut l).await?;
            l[0] as usize
        }
        _ => return Err(err("malformed SOCKS5 reply")),
    };
    let mut rest = vec![0u8; skip + 2];
    s.read_exact(&mut rest).await?;
    Ok(())
}

fn socks5_reply_text(code: u8) -> &'static str {
    match code {
        1 => "general failure",
        2 => "connection not allowed by ruleset",
        3 => "network unreachable",
        4 => "host unreachable",
        5 => "connection refused",
        6 => "TTL expired",
        7 => "command not supported",
        8 => "address type not supported",
        _ => "unknown error",
    }
}

pub async fn http_connect<S>(
    s: &mut S,
    creds: Option<(&str, &str)>,
    host: &str,
    port: u16,
) -> io::Result<()>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let authority = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let mut req = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");
    if let Some((user, pass)) = creds {
        let mut raw = format!("{user}:{pass}");
        req.push_str(&format!(
            "Proxy-Authorization: Basic {}\r\n",
            base64(raw.as_bytes())
        ));
        zeroize::Zeroize::zeroize(&mut raw);
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).await?;
    zeroize::Zeroize::zeroize(&mut req);

    // Read byte by byte up to the end of the header so no tunnelled bytes
    // (the SSH banner) are consumed.
    let mut buf = Vec::with_capacity(256);
    let mut b = [0u8; 1];
    while !buf.ends_with(b"\r\n\r\n") {
        if buf.len() >= MAX_HTTP_HEADER {
            return Err(err("HTTP proxy response header too large"));
        }
        if s.read(&mut b).await? == 0 {
            return Err(err("HTTP proxy closed the connection"));
        }
        buf.push(b[0]);
    }
    let head = String::from_utf8_lossy(&buf);
    let status_line = head.lines().next().unwrap_or("");
    let code = status_line.split_whitespace().nth(1).unwrap_or("");
    match code {
        "200" => Ok(()),
        "407" => Err(err("HTTP proxy requires authentication (407)")),
        _ => Err(err(format!("HTTP proxy refused: {status_line}"))),
    }
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_waits_as_long_as_linux_for_an_answer() {
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::Networking::WinSock::{getsockopt, IPPROTO_TCP, TCP_MAXRT};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let s = connect(&ProxyConfig::default(), None, "127.0.0.1", port)
            .await
            .unwrap();
        let (mut v, mut len) = (0u32, 4i32);
        // SAFETY: `v` has the four bytes `len` says.
        let r = unsafe {
            getsockopt(
                s.as_raw_socket() as usize,
                IPPROTO_TCP,
                TCP_MAXRT,
                (&raw mut v).cast(),
                &raw mut len,
            )
        };
        assert_eq!((r, v), (0, 900));
    }
    use tokio::io::duplex;

    #[test]
    fn base64_matches_rfc4648() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"user:pa ss"), "dXNlcjpwYSBzcw==");
    }

    #[tokio::test]
    async fn socks5_with_password() {
        let (mut client, mut server) = duplex(1024);
        let srv = tokio::spawn(async move {
            let mut g = [0u8; 4];
            server.read_exact(&mut g).await.unwrap();
            assert_eq!(g, [5, 2, 0, 2]);
            server.write_all(&[5, 2]).await.unwrap();
            let mut a = [0u8; 2 + 1 + 1 + 2];
            server.read_exact(&mut a).await.unwrap();
            assert_eq!(&a, &[1, 1, b'u', 2, b'p', b'w']);
            server.write_all(&[1, 0]).await.unwrap();
            let mut c = [0u8; 5 + 7 + 2];
            server.read_exact(&mut c).await.unwrap();
            assert_eq!(&c[..5], &[5, 1, 0, 3, 7]);
            assert_eq!(&c[5..12], b"example");
            assert_eq!(&c[12..], &22u16.to_be_bytes());
            server
                .write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 22, b'S'])
                .await
                .unwrap();
        });
        socks5_handshake(&mut client, Some(("u", "pw")), "example", 22)
            .await
            .unwrap();
        // The byte after the reply belongs to the tunnel.
        let mut next = [0u8; 1];
        client.read_exact(&mut next).await.unwrap();
        assert_eq!(next[0], b'S');
        srv.await.unwrap();
    }

    #[tokio::test]
    async fn socks5_failure_is_reported() {
        let (mut client, mut server) = duplex(1024);
        tokio::spawn(async move {
            let mut g = [0u8; 3];
            server.read_exact(&mut g).await.unwrap();
            server.write_all(&[5, 0]).await.unwrap();
            let mut c = [0u8; 5 + 1 + 2];
            server.read_exact(&mut c).await.unwrap();
            server
                .write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0])
                .await
                .unwrap();
        });
        let e = socks5_handshake(&mut client, None, "h", 22)
            .await
            .unwrap_err();
        assert!(e.to_string().contains("connection refused"));
    }

    #[tokio::test]
    async fn http_connect_ok_and_denied() {
        let (mut client, mut server) = duplex(4096);
        tokio::spawn(async move {
            let mut buf = vec![0u8; 512];
            let n = server.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            assert!(req.starts_with("CONNECT host:2222 HTTP/1.1\r\n"));
            assert!(req.contains("Proxy-Authorization: Basic dTpw\r\n"));
            server
                .write_all(b"HTTP/1.1 200 Connection established\r\n\r\nSSH-")
                .await
                .unwrap();
        });
        http_connect(&mut client, Some(("u", "p")), "host", 2222)
            .await
            .unwrap();
        let mut rest = [0u8; 4];
        client.read_exact(&mut rest).await.unwrap();
        assert_eq!(&rest, b"SSH-");

        let (mut client, mut server) = duplex(4096);
        tokio::spawn(async move {
            let mut buf = vec![0u8; 512];
            let _ = server.read(&mut buf).await.unwrap();
            server
                .write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n")
                .await
                .unwrap();
        });
        let e = http_connect(&mut client, None, "host", 22)
            .await
            .unwrap_err();
        assert!(e.to_string().contains("407"));
    }
}
