//! Saved connection ("session") model.
//!
//! A [`SessionConfig`] never contains secrets. Passwords and passphrases are
//! either asked for at connect time or kept in the OS credential store
//! (Phase 7), referenced only by the session id. Unknown JSON fields are kept
//! in [`SessionConfig::extra`] so files written by newer versions (or
//! importers) round-trip without data loss.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use uuid::Uuid;

/// Seconds since the Unix epoch.
pub fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    #[default]
    Ssh,
    Sftp,
    Ftp,
    FtpsExplicit,
    FtpsImplicit,
    LocalShell,
}

impl Protocol {
    pub const ALL: [Protocol; 6] = [
        Protocol::Ssh,
        Protocol::Sftp,
        Protocol::Ftp,
        Protocol::FtpsExplicit,
        Protocol::FtpsImplicit,
        Protocol::LocalShell,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Protocol::Ssh => "SSH",
            Protocol::Sftp => "SFTP",
            Protocol::Ftp => "FTP (unencrypted)",
            Protocol::FtpsExplicit => "FTPS — explicit TLS",
            Protocol::FtpsImplicit => "FTPS — implicit TLS",
            Protocol::LocalShell => "Local shell",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Protocol::Ssh => "SSH",
            Protocol::Sftp => "SFTP",
            Protocol::Ftp => "FTP",
            Protocol::FtpsExplicit | Protocol::FtpsImplicit => "FTPS",
            Protocol::LocalShell => "LOCAL",
        }
    }

    pub fn default_port(self) -> u16 {
        match self {
            Protocol::Ssh | Protocol::Sftp => 22,
            Protocol::Ftp | Protocol::FtpsExplicit => 21,
            Protocol::FtpsImplicit => 990,
            Protocol::LocalShell => 0,
        }
    }

    /// `false` only for plain FTP. RustermX never downgrades a secure
    /// protocol to this one.
    pub fn is_encrypted(self) -> bool {
        !matches!(self, Protocol::Ftp)
    }

    pub fn is_ssh_based(self) -> bool {
        matches!(self, Protocol::Ssh | Protocol::Sftp)
    }

    pub fn is_ftp_based(self) -> bool {
        matches!(
            self,
            Protocol::Ftp | Protocol::FtpsExplicit | Protocol::FtpsImplicit
        )
    }

    pub fn needs_host(self) -> bool {
        !matches!(self, Protocol::LocalShell)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AuthMethod {
    #[default]
    Password,
    PublicKey,
    Agent,
    KeyboardInteractive,
}

impl AuthMethod {
    pub const ALL: [AuthMethod; 4] = [
        AuthMethod::Password,
        AuthMethod::PublicKey,
        AuthMethod::Agent,
        AuthMethod::KeyboardInteractive,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AuthMethod::Password => "Password",
            AuthMethod::PublicKey => "Private key",
            AuthMethod::Agent => "SSH agent",
            AuthMethod::KeyboardInteractive => "Keyboard-interactive",
        }
    }
}

/// A secret a session can have saved in the credential store. The secret
/// itself never appears in the session file, only which kinds are saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretKind {
    /// SSH or FTP login password.
    Password,
    /// Passphrase of the session's private key.
    Passphrase,
    /// Password for the session's proxy.
    ProxyPassword,
}

impl SecretKind {
    pub const ALL: [SecretKind; 3] = [
        SecretKind::Password,
        SecretKind::Passphrase,
        SecretKind::ProxyPassword,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            SecretKind::Password => "password",
            SecretKind::Passphrase => "passphrase",
            SecretKind::ProxyPassword => "proxy-password",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SecretKind::Password => "Password",
            SecretKind::Passphrase => "Key passphrase",
            SecretKind::ProxyPassword => "Proxy password",
        }
    }
}

/// Where the secret for a session lives. Never the secret itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CredentialState {
    /// Nothing stored: the user is asked when connecting.
    #[default]
    NotStored,
    /// One or more secrets saved in the credential store (OS keyring or the
    /// master-password vault); which ones is in `SessionConfig::saved_secrets`.
    #[serde(alias = "os_keyring")]
    Saved,
    /// Imported or restored session whose credentials could not be migrated.
    RequiresInput,
}

impl CredentialState {
    pub fn describe(self) -> &'static str {
        match self {
            CredentialState::NotStored => "Asked when connecting",
            CredentialState::Saved => "Saved in the credential store",
            CredentialState::RequiresInput => "Not migrated — enter credentials on first connect",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProxyKind {
    #[default]
    None,
    Socks5,
    Http,
}

impl ProxyKind {
    pub fn label(self) -> &'static str {
        match self {
            ProxyKind::None => "No proxy",
            ProxyKind::Socks5 => "SOCKS5",
            ProxyKind::Http => "HTTP CONNECT",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ProxyConfig {
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    pub username: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FtpOptions {
    pub passive: bool,
    pub verify_tls: bool,
}

impl Default for FtpOptions {
    fn default() -> Self {
        Self {
            passive: true,
            verify_tls: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionConfig {
    pub id: Uuid,
    pub name: String,
    pub protocol: Protocol,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth: AuthMethod,
    pub private_key_path: Option<PathBuf>,
    pub credential: CredentialState,
    /// Secrets of this session kept in the credential store.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub saved_secrets: BTreeSet<SecretKind>,
    pub proxy: ProxyConfig,
    /// Another saved SSH session used as bastion / jump host.
    pub jump_host: Option<Uuid>,
    /// Ports opened while the session is connected.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub forwards: Vec<super::forward::PortForward>,
    pub connect_timeout_secs: u32,
    /// 0 disables keepalive.
    pub keepalive_secs: u32,
    /// Come back to the same shell after a lost connection (`None`: as in the
    /// settings).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume_shell: Option<bool>,
    pub startup_command: String,
    pub remote_directory: String,
    pub local_directory: Option<PathBuf>,
    pub terminal_type: String,
    pub notes: String,
    pub tags: Vec<String>,
    pub favorite: bool,
    /// Slash-separated group path, e.g. `Production/Databases`. Empty = root.
    pub group: String,
    /// Per-session terminal theme override (theme id).
    pub theme: Option<String>,
    /// Per-session terminal font (`None`: the default font).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_family: Option<String>,
    /// Per-session terminal font size (`None`: the default size).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f32>,
    /// OS mark shown in the session list; `Auto` guesses from the name.
    #[serde(rename = "os")]
    pub os_kind: OsKind,
    pub ftp: FtpOptions,
    pub created_at: u64,
    pub last_connected_at: Option<u64>,
    /// Unknown fields, preserved for forward compatibility and importers.
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            name: String::new(),
            protocol: Protocol::Ssh,
            host: String::new(),
            port: 22,
            username: String::new(),
            auth: AuthMethod::Password,
            private_key_path: None,
            credential: CredentialState::NotStored,
            saved_secrets: BTreeSet::new(),
            proxy: ProxyConfig::default(),
            jump_host: None,
            forwards: Vec::new(),
            connect_timeout_secs: 15,
            keepalive_secs: 30,
            resume_shell: None,
            startup_command: String::new(),
            remote_directory: String::new(),
            local_directory: None,
            terminal_type: "xterm-256color".into(),
            notes: String::new(),
            tags: Vec::new(),
            favorite: false,
            group: String::new(),
            theme: None,
            font_family: None,
            font_size: None,
            os_kind: OsKind::Auto,
            ftp: FtpOptions::default(),
            created_at: now_unix(),
            last_connected_at: None,
            extra: BTreeMap::new(),
        }
    }
}

impl SessionConfig {
    /// Records that a secret was saved to (or removed from) the credential
    /// store, keeping `credential` in step.
    pub fn set_secret_saved(&mut self, kind: SecretKind, saved: bool) {
        if saved {
            self.saved_secrets.insert(kind);
            self.credential = CredentialState::Saved;
        } else {
            self.saved_secrets.remove(&kind);
            if self.saved_secrets.is_empty() && self.credential == CredentialState::Saved {
                self.credential = CredentialState::NotStored;
            }
        }
    }

    /// Forgets that any secret is saved (export, duplicate, import). A
    /// session that had saved secrets is marked as needing them again.
    pub fn clear_saved_secrets(&mut self) {
        self.saved_secrets.clear();
        if self.credential == CredentialState::Saved {
            self.credential = CredentialState::RequiresInput;
        }
    }

    pub fn new(name: impl Into<String>, protocol: Protocol) -> Self {
        Self {
            name: name.into(),
            protocol,
            port: protocol.default_port(),
            ..Default::default()
        }
    }

    /// `user@host:port`, omitting parts that are empty or default.
    pub fn endpoint(&self) -> String {
        if !self.protocol.needs_host() {
            return "local machine".into();
        }
        let mut s = String::new();
        if !self.username.is_empty() {
            s.push_str(&self.username);
            s.push('@');
        }
        if self.host.contains(':') && !self.host.starts_with('[') {
            // IPv6 literal
            s.push('[');
            s.push_str(&self.host);
            s.push(']');
        } else {
            s.push_str(&self.host);
        }
        if self.port != self.protocol.default_port() {
            s.push(':');
            s.push_str(&self.port.to_string());
        }
        s
    }

    /// Returns human-readable problems; empty means valid.
    pub fn validate(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if self.name.trim().is_empty() {
            errors.push("Session name is required.".into());
        }
        if self.protocol.needs_host() {
            let host = self.host.trim();
            if host.is_empty() {
                errors.push("Host name or IP address is required.".into());
            } else if host.chars().any(char::is_whitespace) {
                errors.push("Host name must not contain spaces.".into());
            }
            if self.port == 0 {
                errors.push("Port must be between 1 and 65535.".into());
            }
        }
        if self.protocol.is_ssh_based()
            && self.auth == AuthMethod::PublicKey
            && self
                .private_key_path
                .as_ref()
                .is_none_or(|p| p.as_os_str().is_empty())
        {
            errors.push("Choose a private key file for key authentication.".into());
        }
        if self.proxy.kind != ProxyKind::None {
            if self.proxy.host.trim().is_empty() {
                errors.push("Proxy host is required when a proxy is enabled.".into());
            }
            if self.proxy.port == 0 {
                errors.push("Proxy port must be between 1 and 65535.".into());
            }
        }
        if self.jump_host == Some(self.id) {
            errors.push("A session cannot use itself as jump host.".into());
        }
        if self.protocol.is_ssh_based() {
            errors.extend(self.forwards.iter().filter_map(|f| f.problem()));
        }
        if self.connect_timeout_secs == 0 {
            errors.push("Connection timeout must be at least 1 second.".into());
        }
        errors
    }

    /// Case-insensitive match of every whitespace-separated token against
    /// name, host, user, group, tags and notes.
    pub fn matches(&self, query: &str) -> bool {
        let hay = format!(
            "{} {} {} {} {} {} {}",
            self.name,
            self.host,
            self.username,
            self.group,
            self.tags.join(" "),
            self.notes,
            self.protocol.short()
        )
        .to_lowercase();
        query
            .split_whitespace()
            .all(|t| hay.contains(&t.to_lowercase()))
    }

    /// Key used for duplicate detection.
    pub fn identity_key(&self) -> (Protocol, String, u16, String) {
        (
            self.protocol,
            self.host.trim().to_lowercase(),
            self.port,
            self.username.trim().to_string(),
        )
    }
}

/// Decodes one session from JSON. A missing `port` means "the protocol's
/// default port" (serde's struct default would otherwise give 22 to every
/// protocol, e.g. for hand-written or imported FTP entries).
pub fn session_from_value(v: Value) -> Result<SessionConfig, serde_json::Error> {
    let has_port = v.get("port").is_some_and(|p| !p.is_null());
    let mut s: SessionConfig = serde_json::from_value(v)?;
    if !has_port {
        s.port = s.protocol.default_port();
    }
    Ok(s)
}

/// Normalises a group path: trims segments, drops empty ones.
pub fn normalize_group(path: &str) -> String {
    path.split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("/")
}

/// Parent of a group path (`a/b` -> `a`, `a` -> ``).
pub fn parent_group(path: &str) -> String {
    match path.rfind('/') {
        Some(i) => path[..i].to_string(),
        None => String::new(),
    }
}

/// Last segment of a group path.
pub fn group_leaf(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// `true` when `path` equals `ancestor` or lies below it.
pub fn group_is_within(path: &str, ancestor: &str) -> bool {
    ancestor.is_empty()
        || path == ancestor
        || (path.len() > ancestor.len()
            && path.starts_with(ancestor)
            && path.as_bytes()[ancestor.len()] == b'/')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_helpers() {
        assert_eq!(normalize_group(" Prod / / DB "), "Prod/DB");
        assert_eq!(parent_group("Prod/DB"), "Prod");
        assert_eq!(parent_group("Prod"), "");
        assert_eq!(group_leaf("Prod/DB"), "DB");
        assert!(group_is_within("Prod/DB", "Prod"));
        assert!(!group_is_within("Production", "Prod"));
        assert!(group_is_within("anything", ""));
    }

    #[test]
    fn endpoint_formatting() {
        let mut s = SessionConfig::new("x", Protocol::Ssh);
        s.host = "example.com".into();
        s.username = "root".into();
        assert_eq!(s.endpoint(), "root@example.com");
        s.port = 2222;
        assert_eq!(s.endpoint(), "root@example.com:2222");
        s.host = "::1".into();
        assert_eq!(s.endpoint(), "root@[::1]:2222");
    }

    #[test]
    fn validation() {
        let mut s = SessionConfig::new("", Protocol::Ssh);
        assert_eq!(s.validate().len(), 2);
        s.name = "a".into();
        s.host = "h".into();
        assert!(s.validate().is_empty());
        s.auth = AuthMethod::PublicKey;
        assert_eq!(s.validate().len(), 1);
        s.jump_host = Some(s.id);
        assert_eq!(s.validate().len(), 2);
    }

    #[test]
    fn unknown_fields_round_trip() {
        let json = r#"{"name":"a","host":"h","future_field":{"x":1}}"#;
        let s: SessionConfig = serde_json::from_str(json).unwrap();
        assert_eq!(s.port, 22);
        assert!(s.extra.contains_key("future_field"));
        let out = serde_json::to_string(&s).unwrap();
        assert!(out.contains("future_field"));
    }

    #[test]
    fn search_tokens() {
        let mut s = SessionConfig::new("Prod Web", Protocol::Ssh);
        s.host = "10.0.0.5".into();
        s.tags = vec!["nginx".into()];
        assert!(s.matches("prod nginx"));
        assert!(s.matches("10.0"));
        assert!(!s.matches("prod mysql"));
    }
}

/// Operating system of a saved session's host, shown as a small coloured
/// mark in the session list and tabs. `Auto` guesses from the session's
/// name, host, group and tags; nothing is sent to the server to find out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OsKind {
    #[default]
    Auto,
    Linux,
    Ubuntu,
    Debian,
    CentOs,
    RedHat,
    Fedora,
    Alpine,
    Arch,
    FreeBsd,
    Windows,
    MacOs,
}

impl OsKind {
    pub const ALL: &'static [OsKind] = &[
        OsKind::Auto,
        OsKind::Linux,
        OsKind::Ubuntu,
        OsKind::Debian,
        OsKind::CentOs,
        OsKind::RedHat,
        OsKind::Fedora,
        OsKind::Alpine,
        OsKind::Arch,
        OsKind::FreeBsd,
        OsKind::Windows,
        OsKind::MacOs,
    ];

    pub fn label(self) -> &'static str {
        match self {
            OsKind::Auto => "Detect from name",
            OsKind::Linux => "Linux",
            OsKind::Ubuntu => "Ubuntu",
            OsKind::Debian => "Debian",
            OsKind::CentOs => "CentOS / Rocky / Alma",
            OsKind::RedHat => "Red Hat",
            OsKind::Fedora => "Fedora",
            OsKind::Alpine => "Alpine",
            OsKind::Arch => "Arch",
            OsKind::FreeBsd => "FreeBSD",
            OsKind::Windows => "Windows",
            OsKind::MacOs => "macOS",
        }
    }

    /// Guesses the OS from free text such as `prod-ubuntu-22` (whole
    /// words, case ignored). `Auto` when nothing matches.
    pub fn guess(text: &str) -> OsKind {
        const WORDS: &[(&str, OsKind)] = &[
            ("ubuntu", OsKind::Ubuntu),
            ("debian", OsKind::Debian),
            ("centos", OsKind::CentOs),
            ("rocky", OsKind::CentOs),
            ("alma", OsKind::CentOs),
            ("almalinux", OsKind::CentOs),
            ("rhel", OsKind::RedHat),
            ("redhat", OsKind::RedHat),
            ("fedora", OsKind::Fedora),
            ("alpine", OsKind::Alpine),
            ("arch", OsKind::Arch),
            ("archlinux", OsKind::Arch),
            ("freebsd", OsKind::FreeBsd),
            ("windows", OsKind::Windows),
            ("win", OsKind::Windows),
            ("macos", OsKind::MacOs),
            ("mac", OsKind::MacOs),
            ("osx", OsKind::MacOs),
            ("linux", OsKind::Linux),
        ];
        let lower = text.to_ascii_lowercase();
        for word in lower.split(|c: char| !c.is_ascii_alphabetic()) {
            if let Some((_, os)) = WORDS.iter().find(|(w, _)| *w == word) {
                return *os;
            }
        }
        OsKind::Auto
    }
}

impl SessionConfig {
    /// The OS to show: the configured one, else a guess from the name,
    /// group, tags and host. `Auto` when unknown.
    pub fn os(&self) -> OsKind {
        if self.os_kind != OsKind::Auto {
            return self.os_kind;
        }
        if self.protocol == Protocol::LocalShell {
            return if cfg!(windows) {
                OsKind::Windows
            } else if cfg!(target_os = "macos") {
                OsKind::MacOs
            } else {
                OsKind::Linux
            };
        }
        std::iter::once(self.name.as_str())
            .chain(std::iter::once(self.group.as_str()))
            .chain(self.tags.iter().map(String::as_str))
            .chain(std::iter::once(self.host.as_str()))
            .map(OsKind::guess)
            .find(|o| *o != OsKind::Auto)
            .unwrap_or(OsKind::Auto)
    }
}

#[cfg(test)]
mod os_tests {
    use super::*;

    #[test]
    fn guesses_os_from_words_only() {
        assert_eq!(OsKind::guess("prod-Ubuntu-22"), OsKind::Ubuntu);
        assert_eq!(OsKind::guess("db.rhel9.local"), OsKind::RedHat);
        assert_eq!(OsKind::guess("winserver"), OsKind::Auto);
        assert_eq!(OsKind::guess("search-archive"), OsKind::Auto);
        assert_eq!(OsKind::guess("arch box"), OsKind::Arch);
    }

    #[test]
    fn explicit_os_wins_and_old_files_load() {
        let mut s = SessionConfig::new("ubuntu-web", Protocol::Ssh);
        assert_eq!(s.os(), OsKind::Ubuntu);
        s.os_kind = OsKind::Debian;
        assert_eq!(s.os(), OsKind::Debian);
        let json = r#"{"name":"x","protocol":"ssh","host":"h"}"#;
        let old: SessionConfig = serde_json::from_str(json).unwrap();
        assert_eq!(old.os_kind, OsKind::Auto);
    }
}
