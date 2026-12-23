//! MobaXterm session importer: `MobaXterm.ini` and exported `.mxtsessions`
//! or `.moba` files.
//!
//! Sessions are the lines of the `[Bookmarks]` and `[Bookmarks_N]` sections;
//! `SubRep` names the folder (`Parent\Child`). A line is
//!
//! ```text
//! name=#icon#connection fields#terminal fields#start mode#comment#colour
//! ```
//!
//! with `%` between the fields of a group. MobaXterm does not publish the
//! format. The positions used here come from a description made by comparing
//! exported sessions (<https://gist.github.com/Ruzgfpegk/ab597838e4abbe8de30d7224afd062ea>).
//! Older versions write fewer fields, so a missing one is never an error.
//!
//! **Passwords are never read.** MobaXterm keeps them in other sections of
//! `MobaXterm.ini`; the one that can stand in a session line (the proxy
//! password of SFTP sessions) is dropped.

use super::windterm::{ImportItem, WindTermImport};
use crate::core::session::{
    normalize_group, AuthMethod, CredentialState, Protocol, ProxyConfig, ProxyKind, SessionConfig,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use uuid::Uuid;

const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
/// Group for gateways that are not a session of their own.
const GATEWAYS: &str = "MobaXterm gateways";

#[derive(Debug, thiserror::Error)]
pub enum MobaXtermError {
    #[error("could not read {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("{0} is too large to be a session file")]
    TooLarge(String),
    #[error(
        "{0} is a packed MobaXterm configuration. In MobaXterm, right-click \"User sessions\", \
         choose \"Export all sessions to file\" and import that .mxtsessions file"
    )]
    Packed(String),
    #[error(
        "{0} does not contain MobaXterm sessions. In MobaXterm, right-click \"User sessions\", \
         choose \"Export all sessions to file\" and import that .mxtsessions file"
    )]
    NoSessions(String),
}

/// `MobaXterm.ini` of an installed MobaXterm, if there is one.
pub fn default_path() -> Option<PathBuf> {
    let dirs = directories::UserDirs::new()?;
    let base = directories::BaseDirs::new()?;
    [
        Some(base.config_dir().join("MobaXterm")),
        dirs.document_dir().map(|d| d.join("MobaXterm")),
    ]
    .into_iter()
    .flatten()
    .map(|d| d.join("MobaXterm.ini"))
    .find(|p| p.is_file())
}

/// `true` if the text has a section with MobaXterm sessions.
pub fn looks_like_mobaxterm(text: &str) -> bool {
    text.lines()
        .filter_map(section)
        .any(|s| is_bookmarks(&s.to_ascii_lowercase()))
        || text.lines().any(|l| session_line(l).is_some())
}

pub fn load(path: &Path) -> Result<WindTermImport, MobaXtermError> {
    let shown = path.display().to_string();
    let io = |source| MobaXtermError::Io {
        path: shown.clone(),
        source,
    };
    if std::fs::metadata(path).map_err(io)?.len() > MAX_FILE_BYTES {
        return Err(MobaXtermError::TooLarge(shown));
    }
    let bytes = std::fs::read(path).map_err(io)?;
    if bytes.starts_with(b"PK\x03\x04") {
        return Err(MobaXtermError::Packed(shown));
    }
    let home = directories::BaseDirs::new()
        .map(|d| d.home_dir().to_path_buf())
        .unwrap_or_default();
    let mut import = parse(&decode(&bytes), &shown, &home)?;
    import.files = vec![path.to_path_buf()];
    Ok(import)
}

/// Text of a session file: UTF-8 (with or without BOM), UTF-16 with BOM, or
/// the Windows-1252 that MobaXterm writes.
pub fn decode(bytes: &[u8]) -> String {
    let utf16 = |b: &[u8], f: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = b.as_chunks::<2>().0.iter().map(|c| f(*c)).collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xff, 0xfe, rest @ ..] => return utf16(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => return utf16(rest, u16::from_be_bytes),
        _ => {}
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.trim_start_matches('\u{feff}').to_string(),
        Err(_) => bytes.iter().map(|b| cp1252(*b)).collect(),
    }
}

fn cp1252(b: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}',
        'ž', 'Ÿ',
    ];
    match b {
        0x80..=0x9f => HIGH[usize::from(b - 0x80)],
        _ => char::from(b),
    }
}

/// Name of a `[section]` line.
fn section(line: &str) -> Option<&str> {
    line.trim().strip_prefix('[')?.strip_suffix(']')
}

/// `bookmarks` or `bookmarks_<number>`.
fn is_bookmarks(name: &str) -> bool {
    name.strip_prefix("bookmarks").is_some_and(|rest| {
        rest.is_empty()
            || rest
                .strip_prefix('_')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// Splits a session line into its name and the groups after the icon. The
/// name may itself contain `=`.
fn session_line(line: &str) -> Option<(&str, Vec<&str>)> {
    for (i, _) in line.match_indices('=') {
        let value = line[i + 1..].trim_start();
        // ";  logout" stands here when the reconnection message is off.
        let value = value.strip_prefix(';').map_or(value, |v| {
            v.trim_start()
                .strip_prefix("logout")
                .map_or(v, str::trim_start)
        });
        let Some(rest) = value.strip_prefix('#') else {
            continue;
        };
        let mut parts = rest.split('#');
        let icon = parts.next().unwrap_or_default();
        if icon.is_empty() || !icon.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let parts: Vec<&str> = parts.collect();
        let kind = parts.first().and_then(|p| p.split('%').next());
        if kind.is_some_and(|k| k.trim().parse::<u32>().is_ok()) {
            return Some((line[..i].trim(), parts));
        }
    }
    None
}

/// Undoes the replacements MobaXterm makes for its separators.
fn unescape(s: &str) -> String {
    s.replace("__PTVIRG__", ";")
        .replace("__DBLQUO__", "\"")
        .replace("__PIPE__", "|")
        .replace("__PERCENT__", "%")
        .replace("__DIEZE__", "#")
        .trim()
        .to_string()
}

/// Fields of a group; a missing one reads as empty.
struct Fields<'a>(Vec<&'a str>);

impl<'a> Fields<'a> {
    fn new(group: Option<&&'a str>) -> Self {
        Self(group.map(|g| g.split('%').collect()).unwrap_or_default())
    }

    fn raw(&self, i: usize) -> &'a str {
        self.0.get(i).copied().unwrap_or_default().trim()
    }

    fn text(&self, i: usize) -> String {
        unescape(self.raw(i))
    }

    /// A list with one entry per gateway.
    fn list(&self, i: usize) -> Vec<String> {
        self.raw(i).split("__PIPE__").map(unescape).collect()
    }
}

/// Protocol of a MobaXterm session type, or its name if RustermX has none.
fn protocol(kind: u32) -> Result<(Protocol, &'static str), String> {
    Ok(match kind {
        0 => (Protocol::Ssh, "SSH"),
        6 => (Protocol::Ftp, "FTP"),
        7 => (Protocol::Sftp, "SFTP"),
        10 => (Protocol::LocalShell, "Shell"),
        12 => (Protocol::Ssh, "Mosh"),
        14 => (Protocol::LocalShell, "WSL"),
        1 => return Err("Telnet".into()),
        2 => return Err("Rsh".into()),
        3 => return Err("Xdmcp".into()),
        4 => return Err("RDP".into()),
        5 => return Err("VNC".into()),
        8 => return Err("Serial".into()),
        9 => return Err("File".into()),
        11 => return Err("Browser".into()),
        13 => return Err("AWS S3".into()),
        n => return Err(format!("type {n}")),
    })
}

struct Gateway {
    host: String,
    port: u16,
    user: String,
    key: Option<PathBuf>,
}

/// `name` is used in messages, `home` stands for the profile folder.
pub fn parse(text: &str, name: &str, home: &Path) -> Result<WindTermImport, MobaXtermError> {
    let mut out = WindTermImport::default();
    let mut gateways = Vec::new();
    // A .moba file has no section, only the session line.
    let mut inside = true;
    let mut group = String::new();
    for line in text.lines() {
        if let Some(s) = section(line) {
            inside = is_bookmarks(&s.to_ascii_lowercase());
            group.clear();
            continue;
        }
        if !inside || line.trim().is_empty() {
            continue;
        }
        match line.split_once('=') {
            Some((k, v)) if k.trim().eq_ignore_ascii_case("SubRep") => {
                let path: Vec<&str> = v
                    .split(['\\', '/'])
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
                    .collect();
                group = normalize_group(&unescape(&path.join("/")));
                continue;
            }
            Some((k, _)) if k.trim().eq_ignore_ascii_case("ImgNum") => continue,
            _ => {}
        }
        match session_line(line) {
            Some((name, parts)) => {
                let (item, via) = convert(name, &parts, &group, home);
                out.items.push(item);
                gateways.push(via);
            }
            None => out.malformed += 1,
        }
    }
    if out.items.is_empty() {
        return Err(MobaXtermError::NoSessions(name.to_string()));
    }
    resolve_gateways(&mut out.items, gateways);
    Ok(out)
}

fn convert(name: &str, parts: &[&str], group: &str, home: &Path) -> (ImportItem, Vec<Gateway>) {
    let f = Fields::new(parts.first());
    let term = Fields::new(parts.get(1));
    let mut review = Vec::new();
    let mut via = Vec::new();
    let mut credentials_dropped = false;

    let kind = f.raw(0).parse().unwrap_or(u32::MAX);
    let (proto, source, unsupported) = match protocol(kind) {
        Ok((p, n)) => (p, n.to_string(), None),
        Err(n) => {
            let why = format!("{n} sessions are not supported by RustermX");
            (Protocol::Ssh, n, Some(why))
        }
    };
    let mut s = SessionConfig::new(unescape(name), proto);
    s.group = group.to_string();
    if let Some(c) = parts.get(3) {
        s.notes = unescape(c);
    }

    if proto == Protocol::LocalShell {
        if s.name.is_empty() {
            s.name = source.clone();
        }
        review.push(
            "RustermX opens the default shell; the shell settings were not taken over.".into(),
        );
    } else {
        s.host = f.text(1);
        match f.raw(2) {
            "" => {}
            p => match p.parse::<u16>() {
                Ok(n) if n > 0 => s.port = n,
                _ if unsupported.is_some() => {}
                _ => review.push(format!(
                    "The port \"{p}\" is not valid; {} is used.",
                    s.port
                )),
            },
        }
        // "<default>": the login set in MobaXterm's own settings.
        if !f.raw(3).starts_with('<') {
            s.username = f.text(3);
        }
        if s.name.is_empty() {
            s.name = s.host.clone();
        }
    }

    match kind {
        0 => {
            s.startup_command = f.text(7);
            key_file(&f.text(14), home, &mut s, &mut review);
            via = gateways(&f, home);
            match f.raw(19) {
                "" | "0" => {}
                "2" => proxy(&mut s, ProxyKind::Socks5, &f, 20),
                "3" => proxy(&mut s, ProxyKind::Http, &f, 20),
                _ => review.push(
                    "Its proxy type is not supported; set a SOCKS5 or HTTP proxy or a jump host."
                        .into(),
                ),
            }
            // MobaXterm's own default is plain "xterm"; RustermX's has more colours.
            if let t @ ("vt100" | "vt220") = term.raw(13) {
                s.terminal_type = t.into();
            }
        }
        7 => {
            s.remote_directory = f.text(6);
            key_file(&f.text(9), home, &mut s, &mut review);
            match f.raw(10) {
                "" | "0" => {}
                "3" | "4" => proxy(&mut s, ProxyKind::Socks5, &f, 11),
                "5" | "6" => proxy(&mut s, ProxyKind::Http, &f, 11),
                _ => review.push(
                    "Its proxy type is not supported; set a SOCKS5 or HTTP proxy or a jump host."
                        .into(),
                ),
            }
            credentials_dropped = !f.raw(14).is_empty();
            let local = f.text(15);
            if !local.is_empty() {
                s.local_directory = Some(expand(&local, home));
            }
        }
        6 => review.push(
            "Check the encryption: MobaXterm's FTPS setting cannot be read from the file.".into(),
        ),
        12 => review.push("Mosh is not supported; the session uses SSH.".into()),
        _ => {}
    }
    if credentials_dropped {
        s.credential = CredentialState::RequiresInput;
    }
    s.tags.push("mobaxterm".into());
    let item = ImportItem {
        session: s,
        source_protocol: source,
        unsupported,
        review,
        credentials_dropped,
        duplicate_of: None,
        duplicate_in_file: false,
        jump_ref: None,
        selected: false,
        edited: false,
    };
    (item, via)
}

/// Host, port and user of a proxy stand next to each other.
fn proxy(s: &mut SessionConfig, kind: ProxyKind, f: &Fields, at: usize) {
    s.proxy = ProxyConfig {
        kind,
        host: f.text(at),
        port: f.raw(at + 1).parse().unwrap_or(1080),
        username: f.text(at + 2),
    };
}

fn key_file(path: &str, home: &Path, s: &mut SessionConfig, review: &mut Vec<String>) {
    if path.is_empty() {
        return;
    }
    let path = expand(path, home);
    if !path.is_file() {
        review.push(format!("The key file {} does not exist.", path.display()));
    }
    s.auth = AuthMethod::PublicKey;
    s.private_key_path = Some(path);
}

/// Replaces the names MobaXterm writes for folders of the computer.
fn expand(path: &str, home: &Path) -> PathBuf {
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    let path = path.replace("_CurrentDrive_:", &drive);
    let path = path.replace("_CurrentDrive_", drive.trim_end_matches(':'));
    let user = directories::UserDirs::new();
    let folder =
        |d: Option<&Path>, name: &str| d.map(Path::to_path_buf).unwrap_or_else(|| home.join(name));
    for (token, dir) in [
        ("_ProfileDir_", home.to_path_buf()),
        (
            "_MyDocuments_",
            folder(user.as_ref().and_then(|u| u.document_dir()), "Documents"),
        ),
        (
            "_DesktopDir_",
            folder(user.as_ref().and_then(|u| u.desktop_dir()), "Desktop"),
        ),
    ] {
        if let Some(rest) = path.strip_prefix(token) {
            return rest
                .split(['\\', '/'])
                .filter(|p| !p.is_empty())
                .fold(dir, |d, p| d.join(p));
        }
    }
    PathBuf::from(path)
}

/// SSH gateways in the order they are passed through.
fn gateways(f: &Fields, home: &Path) -> Vec<Gateway> {
    let (ports, users, keys) = (f.list(9), f.list(10), f.list(15));
    let at = |l: &[String], i: usize| l.get(i).cloned().unwrap_or_default();
    f.list(8)
        .into_iter()
        .enumerate()
        .filter(|(_, h)| !h.is_empty())
        .map(|(i, host)| Gateway {
            host,
            port: at(&ports, i).parse().ok().filter(|p| *p > 0).unwrap_or(22),
            user: at(&users, i),
            key: Some(at(&keys, i))
                .filter(|k| !k.is_empty())
                .map(|k| expand(&k, home)),
        })
        .collect()
}

/// Points each session at its gateway: a session of the file that is reached
/// the same way, or a new one.
fn resolve_gateways(items: &mut Vec<ImportItem>, gateways: Vec<Vec<Gateway>>) {
    /// The hops up to and including a server. Every session's gateway has a
    /// shorter route than the session, so there can be no loops.
    fn step(host: &str, port: u16, user: &str) -> String {
        format!("{user}\n{}\n{port}\u{0}", host.to_ascii_lowercase())
    }
    let mut known: HashMap<String, Uuid> = HashMap::new();
    for (it, via) in items.iter().zip(&gateways) {
        let s = &it.session;
        if s.protocol != Protocol::Ssh || it.unsupported.is_some() || s.host.is_empty() {
            continue;
        }
        let mut route: String = via.iter().map(|g| step(&g.host, g.port, &g.user)).collect();
        route.push_str(&step(&s.host, s.port, &s.username));
        known.entry(route).or_insert(s.id);
    }
    for (i, via) in gateways.into_iter().enumerate() {
        let mut previous = None;
        let mut route = String::new();
        let shown: Vec<String> = via.iter().map(|g| g.host.clone()).collect();
        for g in via {
            route.push_str(&step(&g.host, g.port, &g.user));
            let id = *known.entry(route.clone()).or_insert_with(|| {
                let title = if g.user.is_empty() {
                    g.host.clone()
                } else {
                    format!("{}@{}", g.user, g.host)
                };
                let mut s = SessionConfig::new(format!("{title} (gateway)"), Protocol::Ssh);
                s.group = GATEWAYS.into();
                s.host = g.host;
                s.port = g.port;
                s.username = g.user;
                s.jump_host = previous;
                s.tags.push("mobaxterm".into());
                let mut review = Vec::new();
                if let Some(k) = g.key {
                    if !k.is_file() {
                        review.push(format!("The key file {} does not exist.", k.display()));
                    }
                    s.auth = AuthMethod::PublicKey;
                    s.private_key_path = Some(k);
                }
                let id = s.id;
                items.push(ImportItem {
                    session: s,
                    source_protocol: "SSH".into(),
                    unsupported: None,
                    review,
                    credentials_dropped: false,
                    duplicate_of: None,
                    duplicate_in_file: false,
                    jump_ref: None,
                    selected: false,
                    edited: false,
                });
                id
            });
            previous = Some(id);
        }
        if previous.is_some() {
            items[i].session.jump_host = previous;
            items[i].jump_ref = Some(shown.join(", "));
        }
    }
}
