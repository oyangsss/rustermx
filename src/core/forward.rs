//! Port forwarding rules of a saved session.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ForwardKind {
    /// A port on this computer leads to a host the server can reach (`-L`).
    #[default]
    Local,
    /// A port on the server leads to a host this computer can reach (`-R`).
    Remote,
    /// A SOCKS5 proxy on this computer that connects from the server (`-D`).
    Dynamic,
}

impl ForwardKind {
    pub const ALL: [ForwardKind; 3] = [
        ForwardKind::Local,
        ForwardKind::Remote,
        ForwardKind::Dynamic,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ForwardKind::Local => "Local",
            ForwardKind::Remote => "Remote",
            ForwardKind::Dynamic => "SOCKS proxy",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            ForwardKind::Local => "Open a port here that leads to a host the server can reach",
            ForwardKind::Remote => "Open a port on the server that leads to a host reachable here",
            ForwardKind::Dynamic => "Open a SOCKS5 proxy here; connections go out from the server",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct PortForward {
    pub kind: ForwardKind,
    /// Address the port is opened on. Loopback unless the user widens it.
    pub bind: String,
    pub listen_port: u16,
    /// Where connections go (unused by [`ForwardKind::Dynamic`]).
    pub host: String,
    pub port: u16,
    pub enabled: bool,
}

impl Default for PortForward {
    fn default() -> Self {
        Self {
            kind: ForwardKind::Local,
            bind: LOOPBACK.into(),
            listen_port: 0,
            host: LOOPBACK.into(),
            port: 0,
            enabled: true,
        }
    }
}

const LOOPBACK: &str = "127.0.0.1";

impl PortForward {
    /// The address to open the port on.
    pub fn bind_address(&self) -> &str {
        match self.bind.trim() {
            "" => LOOPBACK,
            // As in ssh_config.
            "*" => "0.0.0.0",
            b => b,
        }
    }

    /// Other computers can reach the port.
    pub fn is_exposed(&self) -> bool {
        let b = self.bind_address();
        !b.eq_ignore_ascii_case("localhost")
            && !b.parse::<std::net::IpAddr>().is_ok_and(|a| a.is_loopback())
    }

    pub fn listen(&self) -> String {
        join_host_port(self.bind_address(), self.listen_port)
    }

    pub fn target(&self) -> String {
        match self.kind {
            ForwardKind::Dynamic => "SOCKS5".into(),
            _ => join_host_port(self.host.trim(), self.port),
        }
    }

    pub fn problem(&self) -> Option<String> {
        if self.listen_port == 0 {
            return Some("Port forwarding: enter the port to open.".into());
        }
        if self.kind != ForwardKind::Dynamic {
            if self.host.trim().is_empty() || self.host.trim().contains(char::is_whitespace) {
                return Some(format!(
                    "Port forwarding {}: enter the destination host.",
                    self.listen_port
                ));
            }
            if self.port == 0 {
                return Some(format!(
                    "Port forwarding {}: enter the destination port.",
                    self.listen_port
                ));
            }
        }
        None
    }
}

/// `host:port`, with brackets around an IPv6 address.
pub fn join_host_port(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_loopback_is_private() {
        let mut f = PortForward::default();
        for b in ["", "127.0.0.1", "localhost", "::1", "127.0.0.9"] {
            f.bind = b.into();
            assert!(!f.is_exposed(), "{b}");
        }
        for b in ["*", "0.0.0.0", "::", "192.168.1.5"] {
            f.bind = b.into();
            assert!(f.is_exposed(), "{b}");
        }
    }

    #[test]
    fn incomplete_rules_are_reported() {
        let mut f = PortForward::default();
        assert!(f.problem().is_some());
        f.listen_port = 8080;
        assert!(f.problem().is_some());
        f.kind = ForwardKind::Dynamic;
        assert_eq!(f.problem(), None);
        f.kind = ForwardKind::Local;
        f.port = 80;
        assert_eq!(f.problem(), None);
        f.host = "fe80::1".into();
        assert_eq!(f.target(), "[fe80::1]:80");
    }
}
