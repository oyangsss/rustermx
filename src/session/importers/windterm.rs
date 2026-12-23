//! WindTerm session importer.
//!
//! WindTerm keeps its sessions in one JSON file,
//! `profiles/default.v10/terminal/user.sessions`: an array of flat objects
//! whose keys are dotted setting names. The keys this importer maps were
//! taken from WindTerm's own issue tracker and user scripts (WindTerm does not
//! publish a schema):
//!
//! | WindTerm key               | RustermX field                |
//! |----------------------------|------------------------------|
//! | `session.label`            | name                         |
//! | `session.target`           | `user@host[:port]`           |
//! | `session.port`             | port                         |
//! | `session.protocol`         | protocol (SSH, SFTP, FTP, Shell) |
//! | `session.group`            | group path                   |
//! | `session.uuid`             | id (used to resolve jump hosts) |
//! | `session.connectionTimeout`| connect timeout (seconds)    |
//!
//! Because the schema is undocumented and changes between versions, the
//! parser is deliberately tolerant:
//! * the root may be an array, an object holding arrays (`{"sessions": [...]}`)
//!   or nested folders (`{"label": "Prod", "children": [...]}`); folder names
//!   become group path segments;
//! * numbers may be strings, values may be `null` or missing;
//! * a few aliases (`session.host`, `session.user`, ...) are accepted;
//! * every key that is not mapped is kept, unchanged, in the session's
//!   `windterm_import.fields` metadata instead of being dropped.
//!
//! **Credentials are never migrated.** `session.autoLogin` (WindTerm's saved
//! login, encrypted with the user's master password) and any key that looks
//! like a password, passphrase, token or key material is discarded without
//! being decoded, logged or stored; the session is marked
//! [`CredentialState::RequiresInput`]. A private key *file path* is not a
//! secret and is kept.

use super::json::parse_lenient;
use crate::core::session::{
    normalize_group, now_unix, AuthMethod, CredentialState, Protocol, ProxyConfig, ProxyKind,
    SessionConfig,
};
use crate::session::exporter::{ExportBundle, EXPORT_FORMAT, EXPORT_VERSION};
use crate::session::manager::SessionStore;
use serde_json::{Map, Value};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// Metadata key under which unmapped WindTerm fields are kept.
pub const METADATA_KEY: &str = "windterm_import";

/// Largest file the importer reads (a session file is a few hundred KB).
const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
/// Nesting depth at which folder recursion stops.
const MAX_DEPTH: usize = 32;

#[derive(Debug, thiserror::Error)]
pub enum WindTermError {
    #[error("no WindTerm session file was found in {0}")]
    NotFound(String),
    #[error("{0} is too large to be a session file")]
    TooLarge(String),
    #[error("{path} is not valid JSON (line {line}, column {column})")]
    Json {
        path: String,
        line: usize,
        column: usize,
    },
    #[error("{0} does not contain WindTerm sessions")]
    NotWindTerm(String),
    #[error("could not read {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
}

/// One record from the file, converted and annotated for the preview.
#[derive(Debug, Clone)]
pub struct ImportItem {
    pub session: SessionConfig,
    /// The protocol name as written in the file.
    pub source_protocol: String,
    /// `Some(reason)` when RustermX cannot handle the protocol. The user may
    /// pick a supported protocol instead, which clears it.
    pub unsupported: Option<String>,
    /// Things the user should check (guessed values, unresolved references).
    pub review: Vec<String>,
    /// A saved login existed but was not migrated.
    pub credentials_dropped: bool,
    /// An existing session with the same protocol/host/port/user.
    pub duplicate_of: Option<Uuid>,
    /// Same endpoint as an earlier record in this file.
    pub duplicate_in_file: bool,
    /// Jump-host reference as written in the file, if any.
    pub jump_ref: Option<String>,
    pub selected: bool,
    /// The user edited this record in the preview.
    pub edited: bool,
}

impl ImportItem {
    pub fn is_duplicate(&self) -> bool {
        self.duplicate_of.is_some() || self.duplicate_in_file
    }

    /// Problems that block importing (missing host, invalid port, ...).
    pub fn errors(&self) -> Vec<String> {
        if self.unsupported.is_some() {
            return Vec::new();
        }
        self.session.validate()
    }

    pub fn importable(&self) -> bool {
        self.unsupported.is_none() && self.errors().is_empty()
    }

    pub fn needs_review(&self) -> bool {
        self.unsupported.is_none()
            && (!self.errors().is_empty() || (!self.review.is_empty() && !self.edited))
    }

    /// The user picked a supported protocol for an unsupported record.
    pub fn set_protocol(&mut self, protocol: Protocol) {
        if self.session.protocol != protocol || self.unsupported.is_some() {
            let default_port = self.session.port == self.session.protocol.default_port();
            self.session.protocol = protocol;
            if default_port || self.unsupported.is_some() {
                self.session.port = protocol.default_port();
            }
            if self.unsupported.take().is_some() {
                self.selected = true;
            }
            self.edited = true;
        }
    }
}

/// Result of reading a WindTerm file or profile folder.
#[derive(Debug, Clone, Default)]
pub struct WindTermImport {
    /// Files that were read.
    pub files: Vec<PathBuf>,
    pub items: Vec<ImportItem>,
    /// Entries that are not sessions at all (not an object, no target).
    pub malformed: usize,
    pub warnings: Vec<String>,
}

/// Counts shown at the top of the preview.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Summary {
    pub total: usize,
    pub supported: usize,
    pub review: usize,
    pub duplicates: usize,
    pub unsupported: usize,
    pub need_credentials: usize,
    pub selected: usize,
}

impl WindTermImport {
    pub fn summary(&self) -> Summary {
        let mut s = Summary {
            total: self.items.len(),
            unsupported: self.malformed,
            ..Default::default()
        };
        for it in &self.items {
            if it.unsupported.is_some() {
                s.unsupported += 1;
            } else if it.needs_review() {
                s.review += 1;
            } else {
                s.supported += 1;
            }
            if it.is_duplicate() {
                s.duplicates += 1;
            }
            if it.credentials_dropped && it.unsupported.is_none() {
                s.need_credentials += 1;
            }
            if it.selected && it.importable() {
                s.selected += 1;
            }
        }
        s
    }

    /// Distinct group paths, in first-seen order ("" = no group).
    pub fn groups(&self) -> Vec<String> {
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for it in &self.items {
            if seen.insert(it.session.group.clone()) {
                out.push(it.session.group.clone());
            }
        }
        out
    }

    /// Marks records that match a saved session or an earlier record, and
    /// selects every importable record that is not a duplicate.
    pub fn mark_duplicates(&mut self, store: &SessionStore) {
        self.refresh_duplicates(store);
        for it in &mut self.items {
            it.selected = it.importable() && !it.is_duplicate();
        }
    }

    /// Recomputes the duplicate flags (after an edit) without changing the
    /// selection.
    pub fn refresh_duplicates(&mut self, store: &SessionStore) {
        let mut seen = HashMap::new();
        for (i, it) in self.items.iter_mut().enumerate() {
            it.duplicate_of = store.find_duplicate(&it.session).or_else(|| {
                store
                    .get(it.session.id)
                    .filter(|s| s.identity_key() == it.session.identity_key())
                    .map(|s| s.id)
            });
            let key = it.session.identity_key();
            if it.unsupported.is_some() {
                it.duplicate_in_file = false;
                continue;
            }
            it.duplicate_in_file = seen.contains_key(&key);
            seen.entry(key).or_insert(i);
        }
    }

    /// Builds the bundle for [`crate::session::exporter::apply_import`] from
    /// the selected, importable records. Returns warnings for references
    /// that could not be kept.
    pub fn to_bundle(&self) -> (ExportBundle, Vec<String>) {
        let mut warnings = Vec::new();
        let chosen: Vec<&ImportItem> = self
            .items
            .iter()
            .filter(|i| i.selected && i.importable())
            .collect();
        let chosen_ids: BTreeSet<Uuid> = chosen.iter().map(|i| i.session.id).collect();
        let mut sessions = Vec::new();
        let mut groups = BTreeSet::new();
        for it in chosen {
            let mut s = it.session.clone();
            if let Some(j) = s.jump_host {
                if !chosen_ids.contains(&j) {
                    // The jump host was not imported: use the saved session
                    // it duplicates, if any.
                    let existing = self
                        .items
                        .iter()
                        .find(|o| o.session.id == j)
                        .and_then(|o| o.duplicate_of);
                    if existing.is_none() {
                        warnings.push(format!(
                            "\"{}\": its jump host was not imported; the setting was cleared.",
                            s.name
                        ));
                    }
                    s.jump_host = existing;
                }
            }
            if !s.group.is_empty() {
                groups.insert(s.group.clone());
            }
            sessions.push(s);
        }
        let bundle = ExportBundle {
            secrets: Default::default(),
            format: EXPORT_FORMAT.into(),
            version: EXPORT_VERSION,
            app_version: String::new(),
            exported_at: now_unix(),
            sessions,
            groups: groups.into_iter().collect(),
            themes: Vec::new(),
            settings: None,
            warnings: Vec::new(),
        };
        (bundle, warnings)
    }
}

/// `true` if the JSON holds at least one object with WindTerm `session.*` keys.
pub fn looks_like_windterm(root: &Value) -> bool {
    fn walk(v: &Value, depth: usize) -> bool {
        if depth > MAX_DEPTH {
            return false;
        }
        match v {
            Value::Array(a) => a.iter().any(|v| walk(v, depth + 1)),
            Value::Object(o) => {
                o.keys().any(|k| k.starts_with("session."))
                    || o.values().any(|v| walk(v, depth + 1))
            }
            _ => false,
        }
    }
    walk(root, 0)
}

/// Finds the session file(s) for a path the user picked: a session file
/// itself, a `terminal` folder, a `default.v*` profile, a `profiles` folder
/// or the WindTerm folder that contains `profiles` (or `.wind/profiles`).
/// The newest `default.vN` profile wins. JSON files in a
/// `user.sessions.d` folder next to `user.sessions` are read as well.
pub fn locate(path: &Path) -> Result<Vec<PathBuf>, WindTermError> {
    if path.is_file() {
        return Ok(vec![path.to_path_buf()]);
    }
    let mut roots = vec![path.to_path_buf()];
    for base in [path.to_path_buf(), path.join(".wind")] {
        let profiles = base.join("profiles");
        let profile_parent = if profiles.is_dir() {
            Some(profiles)
        } else if base == path {
            Some(base.clone())
        } else {
            None
        };
        if let Some(dir) = profile_parent {
            let mut versions: Vec<(u32, PathBuf)> = std::fs::read_dir(&dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().to_string();
                    let v = name.strip_prefix("default.v")?.parse::<u32>().ok()?;
                    e.path().is_dir().then(|| (v, e.path()))
                })
                .collect();
            versions.sort_by_key(|v| std::cmp::Reverse(v.0));
            roots.extend(versions.into_iter().map(|(_, p)| p));
        }
    }
    for root in roots {
        for dir in [root.join("terminal"), root.clone()] {
            let main = dir.join("user.sessions");
            if main.is_file() {
                let mut files = vec![main];
                let extra_dir = dir.join("user.sessions.d");
                let mut extra: Vec<PathBuf> = std::fs::read_dir(&extra_dir)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_file())
                    .collect();
                extra.sort();
                files.extend(extra);
                return Ok(files);
            }
        }
    }
    Err(WindTermError::NotFound(path.display().to_string()))
}

/// Reads and parses everything [`locate`] finds for `path`.
pub fn load(path: &Path) -> Result<WindTermImport, WindTermError> {
    let files = locate(path)?;
    let mut out = WindTermImport::default();
    for (n, file) in files.iter().enumerate() {
        let shown = file.display().to_string();
        let text = match read_text(file) {
            Ok(t) => t,
            // An unreadable extra file should not sink the main import.
            Err(e) if n > 0 => {
                out.warnings.push(e.to_string());
                continue;
            }
            Err(e) => return Err(e),
        };
        match parse_json(&text, &shown).and_then(|root| parse_records(&root, &shown)) {
            Ok(part) => {
                out.items.extend(part.items);
                out.malformed += part.malformed;
                out.warnings.extend(part.warnings);
            }
            Err(e) if n > 0 => out.warnings.push(e.to_string()),
            Err(e) => return Err(e),
        }
    }
    out.files = files;
    resolve_jump_hosts(&mut out.items);
    Ok(out)
}

fn read_text(file: &Path) -> Result<String, WindTermError> {
    let shown = file.display().to_string();
    let io = |source| WindTermError::Io {
        path: shown.clone(),
        source,
    };
    let len = std::fs::metadata(file).map_err(io)?.len();
    if len > MAX_FILE_BYTES {
        return Err(WindTermError::TooLarge(shown));
    }
    let bytes = std::fs::read(file).map_err(io)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Parses the text of one session file (`name` is used in messages).
pub fn parse_text(text: &str, name: &str) -> Result<WindTermImport, WindTermError> {
    parse_value(&parse_json(text, name)?, name)
}

fn parse_json(text: &str, name: &str) -> Result<Value, WindTermError> {
    parse_lenient(text).map_err(|e| WindTermError::Json {
        path: name.to_string(),
        line: e.line(),
        column: e.column(),
    })
}

pub fn parse_value(root: &Value, name: &str) -> Result<WindTermImport, WindTermError> {
    let mut out = parse_records(root, name)?;
    resolve_jump_hosts(&mut out.items);
    Ok(out)
}

/// Records of one file, jump hosts not yet resolved (they may point into
/// another file of the same profile).
fn parse_records(root: &Value, name: &str) -> Result<WindTermImport, WindTermError> {
    if !looks_like_windterm(root) {
        return Err(WindTermError::NotWindTerm(name.to_string()));
    }
    let mut out = WindTermImport::default();
    let source = Path::new(name)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| name.to_string());
    collect(root, &[], 0, &source, &mut out);
    Ok(out)
}

const NAME_KEYS: [&str; 5] = ["label", "name", "title", "group", "folder"];

fn collect(v: &Value, groups: &[String], depth: usize, source: &str, out: &mut WindTermImport) {
    if depth > MAX_DEPTH {
        out.warnings
            .push("Some sessions are nested too deeply and were skipped.".into());
        return;
    }
    match v {
        Value::Array(list) => {
            for item in list {
                match item {
                    Value::Object(_) | Value::Array(_) => {
                        collect(item, groups, depth + 1, source, out)
                    }
                    Value::Null => {}
                    _ => out.malformed += 1,
                }
            }
        }
        Value::Object(obj) => {
            if obj.keys().any(|k| k.starts_with("session.")) {
                match convert(obj, groups, source) {
                    Some(item) => out.items.push(item),
                    None => out.malformed += 1,
                }
                return;
            }
            // A folder or a wrapper object: recurse into its containers,
            // adding the folder's name to the group path.
            let mut path = groups.to_vec();
            if let Some(n) = NAME_KEYS
                .iter()
                .find_map(|k| obj.get(*k).and_then(Value::as_str))
                .map(str::trim)
                .filter(|n| !n.is_empty())
            {
                path.extend(split_group(n));
            }
            for child in obj.values() {
                if matches!(child, Value::Array(_) | Value::Object(_)) {
                    collect(child, &path, depth + 1, source, out);
                }
            }
        }
        _ => {}
    }
}

/// Splits a WindTerm group string into path segments (`/` or `\`).
fn split_group(s: &str) -> Vec<String> {
    s.split(['/', '\\'])
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect()
}

/// Key fragments that mark a value as secret. Matched case-insensitively
/// against the whole key; such values are never read or kept.
const SECRET_MARKERS: [&str; 8] = [
    "password",
    "passwd",
    "passphrase",
    "autologin",
    "secret",
    "token",
    "credential",
    "privatekeydata",
];

fn is_secret_key(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    SECRET_MARKERS.iter().any(|m| k.contains(m))
}

fn has_value(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::String(s) => !s.trim().is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
        Value::Bool(b) => *b,
        Value::Number(_) => true,
    }
}

fn as_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.trim().to_string()).filter(|s| !s.is_empty()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn as_u64(v: &Value) -> Option<u64> {
    match v {
        Value::Number(n) => n
            .as_u64()
            .or_else(|| n.as_f64().filter(|f| *f >= 0.0).map(|f| f as u64)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn as_bool(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => n.as_i64().map(|n| n != 0),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "yes" | "on" | "1" => Some(true),
            "false" | "no" | "off" | "0" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// Mapping from WindTerm protocol names. `Err` is the reason it is not supported.
fn map_protocol(name: &str) -> Result<Protocol, String> {
    match name.trim().to_ascii_lowercase().as_str() {
        "ssh" | "ssh2" => Ok(Protocol::Ssh),
        "sftp" => Ok(Protocol::Sftp),
        "ftp" => Ok(Protocol::Ftp),
        "ftps" | "ftpes" => Ok(Protocol::FtpsExplicit),
        "shell" | "local" | "cmd" | "powershell" | "bash" | "wsl" => Ok(Protocol::LocalShell),
        "telnet" => Err("Telnet is not supported by RustermX".into()),
        "serial" => Err("Serial connections are not supported by RustermX".into()),
        "raw" | "tcp" => Err("Raw TCP connections are not supported by RustermX".into()),
        "rlogin" => Err("Rlogin is not supported by RustermX".into()),
        "" => Err("The record has no protocol".into()),
        other => Err(format!("Protocol \"{other}\" is not supported by RustermX")),
    }
}

/// Parsed `[scheme://][user@]host[:port]`.
#[derive(Debug, Default, PartialEq)]
struct Target {
    user: Option<String>,
    host: String,
    port: Option<u16>,
}

fn parse_target(raw: &str) -> Target {
    let mut s = raw.trim();
    if let Some(i) = s.find("://") {
        s = &s[i + 3..];
    }
    s = s.trim_end_matches('/');
    let mut t = Target::default();
    if let Some(i) = s.rfind('@') {
        let user = s[..i].trim();
        if !user.is_empty() {
            t.user = Some(user.to_string());
        }
        s = &s[i + 1..];
    }
    if let Some(rest) = s.strip_prefix('[') {
        // [IPv6]:port
        if let Some(end) = rest.find(']') {
            t.host = rest[..end].to_string();
            t.port = rest[end + 1..]
                .strip_prefix(':')
                .and_then(|p| p.parse().ok());
            return t;
        }
    }
    match s.rsplit_once(':') {
        // Exactly one colon: host:port. More than one: a bare IPv6 address.
        Some((h, p)) if !h.contains(':') => {
            t.host = h.trim().to_string();
            t.port = p.trim().parse().ok();
            if t.port.is_none() {
                t.host = s.to_string();
            }
        }
        _ => t.host = s.trim().to_string(),
    }
    t
}

/// Takes the first present key from `keys`, marking it consumed.
fn take<'a>(
    obj: &'a Map<String, Value>,
    used: &mut BTreeSet<String>,
    keys: &[&str],
) -> Option<&'a Value> {
    for k in keys {
        if let Some(v) = obj.get(*k) {
            used.insert((*k).to_string());
            if !v.is_null() {
                return Some(v);
            }
        }
    }
    None
}

fn convert(obj: &Map<String, Value>, groups: &[String], source: &str) -> Option<ImportItem> {
    let mut used = BTreeSet::new();
    let mut review = Vec::new();

    let target_raw = take(
        obj,
        &mut used,
        &[
            "session.target",
            "session.host",
            "session.address",
            "session.hostname",
        ],
    )
    .and_then(as_text);
    let label = take(
        obj,
        &mut used,
        &["session.label", "session.name", "session.title"],
    )
    .and_then(as_text);
    if target_raw.is_none() && label.is_none() {
        return None;
    }
    let target = target_raw.as_deref().map(parse_target).unwrap_or_default();

    let proto_raw = take(obj, &mut used, &["session.protocol", "session.type"])
        .and_then(as_text)
        .unwrap_or_default();
    let (protocol, unsupported) = if proto_raw.is_empty() {
        review.push("The protocol is missing; SSH was assumed.".into());
        (Protocol::Ssh, None)
    } else {
        match map_protocol(&proto_raw) {
            Ok(p) => (p, None),
            Err(reason) => (Protocol::Ssh, Some(reason)),
        }
    };

    let mut s = SessionConfig::new(label.clone().unwrap_or_default(), protocol);

    if protocol == Protocol::LocalShell {
        // WindTerm's Shell sessions keep the command line in the target.
        if let Some(cmd) = &target_raw {
            s.notes = format!("WindTerm shell command: {cmd}");
            review.push(
                "The shell command was not migrated; RustermX opens the default shell.".into(),
            );
        }
    } else {
        s.host = target.host.clone();
        if let Some(u) = target.user.clone() {
            s.username = u;
        }
    }
    if let Some(u) = take(
        obj,
        &mut used,
        &[
            "session.user",
            "session.username",
            "ssh.user",
            "ssh.username",
        ],
    )
    .and_then(as_text)
    {
        s.username = u;
    }

    match take(obj, &mut used, &["session.port", "ssh.port"]) {
        Some(v) => match as_u64(v).filter(|p| (1..=65535).contains(p)) {
            Some(p) => s.port = p as u16,
            None => {
                review.push(format!(
                    "The port {v} is not valid; the default port was used."
                ));
            }
        },
        None => {
            if let Some(p) = target.port {
                s.port = p;
            }
        }
    }

    if s.name.is_empty() {
        s.name = if s.host.is_empty() {
            "Imported session".into()
        } else {
            s.host.clone()
        };
    }

    // Group: folders the record sits in, then its own group.
    let mut path = groups.to_vec();
    if let Some(g) = take(obj, &mut used, &["session.group", "session.folder"]).and_then(as_text) {
        path.extend(split_group(&g));
    }
    s.group = normalize_group(&path.join("/"));

    if let Some(id) = take(obj, &mut used, &["session.uuid", "session.id"])
        .and_then(as_text)
        .and_then(|u| Uuid::parse_str(u.trim_matches(['{', '}'])).ok())
    {
        s.id = id;
    }
    if let Some(t) = take(
        obj,
        &mut used,
        &["session.connectionTimeout", "session.timeout"],
    )
    .and_then(as_u64)
    {
        if (1..=3600).contains(&t) {
            s.connect_timeout_secs = t as u32;
        }
    }
    if let Some(t) = take(
        obj,
        &mut used,
        &["terminal.type", "session.terminalType", "ssh.terminalType"],
    )
    .and_then(as_text)
    {
        s.terminal_type = t;
    }
    if let Some(d) = take(
        obj,
        &mut used,
        &[
            "session.remoteDirectory",
            "ssh.remoteDirectory",
            "sftp.remoteDirectory",
        ],
    )
    .and_then(as_text)
    {
        s.remote_directory = d;
    }
    if let Some(n) = take(
        obj,
        &mut used,
        &["session.description", "session.comment", "session.notes"],
    )
    .and_then(as_text)
    {
        s.notes = n;
    }
    if let Some(true) =
        take(obj, &mut used, &["session.favorite", "session.starred"]).and_then(as_bool)
    {
        s.favorite = true;
    }
    if let Some(v) = take(
        obj,
        &mut used,
        &[
            "session.keepAliveInterval",
            "ssh.keepAliveInterval",
            "ssh.serverAliveInterval",
        ],
    )
    .and_then(as_u64)
    {
        s.keepalive_secs = v.min(3600) as u32;
    }

    // Pass over the remaining keys: secrets, key files, jump hosts, proxies.
    let mut credentials_dropped = false;
    let mut jump_ref = None;
    for (key, value) in obj {
        if used.contains(key) {
            continue;
        }
        let lower = key.to_ascii_lowercase();
        if is_secret_key(key) {
            used.insert(key.clone());
            credentials_dropped |= has_value(value);
            continue;
        }
        if lower.contains("identityfile")
            || lower.contains("privatekey")
            || lower.ends_with("keyfile")
        {
            used.insert(key.clone());
            match value.as_str().map(str::trim) {
                Some(p) if looks_like_path(p) => {
                    s.private_key_path = Some(PathBuf::from(p));
                    s.auth = AuthMethod::PublicKey;
                }
                Some(p) if !p.is_empty() => {
                    // Inline key material: never kept.
                    credentials_dropped = true;
                }
                _ => {}
            }
            continue;
        }
        if lower.contains("jump") || lower.contains("bastion") || lower.contains("gateway") {
            if let Some(r) = as_text(value) {
                used.insert(key.clone());
                jump_ref = Some(r);
            }
            continue;
        }
        if lower.contains("proxy") && !lower.contains("command") {
            if let Some(p) = parse_proxy(key, value) {
                used.insert(key.clone());
                if s.proxy.kind == ProxyKind::None {
                    s.proxy = p;
                }
            } else if has_value(value) && !matches!(value, Value::Bool(_)) {
                review.push(format!("The proxy setting \"{key}\" was not recognised; it is kept as import metadata."));
            }
            continue;
        }
        if lower.contains("proxycommand") && has_value(value) {
            review.push(
                "A proxy command was not migrated; RustermX does not run proxy commands.".into(),
            );
        }
    }
    if s.auth != AuthMethod::PublicKey {
        if let Some(m) = take(
            obj,
            &mut used,
            &[
                "ssh.authentication",
                "session.authentication",
                "ssh.authMethod",
            ],
        )
        .and_then(as_text)
        {
            let m = m.to_ascii_lowercase();
            if m.contains("agent") {
                s.auth = AuthMethod::Agent;
            } else if m.contains("keyboard") {
                s.auth = AuthMethod::KeyboardInteractive;
            } else if m.contains("publickey") || m.contains("key") {
                s.auth = AuthMethod::PublicKey;
                review.push(
                    "Public-key login was set, but no key file was found; choose one.".into(),
                );
            }
        }
    }
    s.credential = if credentials_dropped {
        CredentialState::RequiresInput
    } else {
        CredentialState::NotStored
    };

    // Keep everything not mapped (never secrets) as migration metadata.
    let fields: Map<String, Value> = obj
        .iter()
        .filter(|(k, _)| !used.contains(*k) && !is_secret_key(k))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let mut meta = Map::new();
    meta.insert("source".into(), Value::String(source.to_string()));
    meta.insert("imported_at".into(), Value::from(now_unix()));
    if !proto_raw.is_empty() {
        meta.insert("protocol".into(), Value::String(proto_raw.clone()));
    }
    if let Some(t) = &target_raw {
        meta.insert("target".into(), Value::String(t.clone()));
    }
    if credentials_dropped {
        meta.insert("credentials".into(), Value::String("not migrated".into()));
    }
    if !fields.is_empty() {
        meta.insert("fields".into(), Value::Object(fields));
    }
    s.extra.insert(METADATA_KEY.into(), Value::Object(meta));
    s.tags.push("windterm".into());
    s.created_at = now_unix();

    Some(ImportItem {
        session: s,
        source_protocol: proto_raw,
        unsupported,
        review,
        credentials_dropped,
        duplicate_of: None,
        duplicate_in_file: false,
        jump_ref,
        selected: false,
        edited: false,
    })
}

fn looks_like_path(p: &str) -> bool {
    !p.is_empty() && !p.contains('\n') && !p.contains("-----BEGIN") && p.len() < 1024
}

/// `socks5://host:port`, `http://host:port` or an object with type/host/port.
fn parse_proxy(key: &str, v: &Value) -> Option<ProxyConfig> {
    let kind_of = |s: &str| {
        let s = s.to_ascii_lowercase();
        if s.contains("socks") {
            Some(ProxyKind::Socks5)
        } else if s.contains("http") {
            Some(ProxyKind::Http)
        } else {
            None
        }
    };
    match v {
        Value::String(s) if s.contains("://") => {
            let kind = kind_of(s.split("://").next()?)?;
            let t = parse_target(s);
            (!t.host.is_empty()).then(|| ProxyConfig {
                kind,
                port: t.port.unwrap_or(if kind == ProxyKind::Socks5 {
                    1080
                } else {
                    8080
                }),
                host: t.host,
                username: t.user.unwrap_or_default(),
            })
        }
        Value::Object(o) => {
            let get = |names: &[&str]| names.iter().find_map(|n| o.get(*n).and_then(as_text));
            let kind = get(&["type", "kind", "protocol"])
                .and_then(|t| kind_of(&t))
                .or_else(|| kind_of(key))?;
            let host = get(&["host", "address", "server"])?;
            let port = get(&["port"]).and_then(|p| p.parse().ok()).unwrap_or(
                if kind == ProxyKind::Socks5 {
                    1080
                } else {
                    8080
                },
            );
            Some(ProxyConfig {
                kind,
                host,
                port,
                username: get(&["user", "username"]).unwrap_or_default(),
            })
        }
        _ => None,
    }
}

/// Points `jump_host` at the record a `jump_ref` names (by uuid, label or
/// target), or asks for review when it names nothing in the file.
fn resolve_jump_hosts(items: &mut [ImportItem]) {
    let refs: Vec<(usize, String)> = items
        .iter()
        .enumerate()
        .filter(|(_, it)| it.session.jump_host.is_none())
        .filter_map(|(i, it)| it.jump_ref.clone().map(|r| (i, r)))
        .collect();
    for (i, r) in refs {
        let needle = r.trim().trim_matches(['{', '}']).to_string();
        let target = items.iter().position(|o| {
            o.session.id.to_string().eq_ignore_ascii_case(&needle)
                || o.session.name == needle
                || o.session
                    .extra
                    .get(METADATA_KEY)
                    .and_then(|m| m.get("target"))
                    .and_then(Value::as_str)
                    == Some(needle.as_str())
        });
        match target {
            Some(t) if t != i && items[t].session.protocol == Protocol::Ssh => {
                items[i].session.jump_host = Some(items[t].session.id);
            }
            _ => items[i].review.push(format!(
                "The jump host \"{r}\" is not in this file; set it after importing."
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets() {
        let t = parse_target("root@10.0.0.5");
        assert_eq!(
            (t.user.as_deref(), t.host.as_str(), t.port),
            (Some("root"), "10.0.0.5", None)
        );
        let t = parse_target("ssh://deploy@web.example.com:2200/");
        assert_eq!(
            (t.user.as_deref(), t.host.as_str(), t.port),
            (Some("deploy"), "web.example.com", Some(2200))
        );
        let t = parse_target("a@b@host");
        assert_eq!((t.user.as_deref(), t.host.as_str()), (Some("a@b"), "host"));
        let t = parse_target("[fe80::1]:22");
        assert_eq!((t.host.as_str(), t.port), ("fe80::1", Some(22)));
        let t = parse_target("fe80::1");
        assert_eq!((t.host.as_str(), t.port), ("fe80::1", None));
    }

    #[test]
    fn secret_keys() {
        for k in [
            "session.autoLogin",
            "ssh.password",
            "ssh.Passphrase",
            "x.authToken",
        ] {
            assert!(is_secret_key(k), "{k}");
        }
        for k in ["session.target", "ssh.x11", "ssh.identityFilePath"] {
            assert!(!is_secret_key(k), "{k}");
        }
    }

    #[test]
    fn proxies() {
        let p = parse_proxy("ssh.proxy", &Value::from("socks5://u@127.0.0.1:9050")).unwrap();
        assert_eq!(
            (p.kind, p.host.as_str(), p.port, p.username.as_str()),
            (ProxyKind::Socks5, "127.0.0.1", 9050, "u")
        );
        let p = parse_proxy(
            "session.httpProxy",
            &serde_json::json!({"host": "proxy.lan", "port": "3128"}),
        )
        .unwrap();
        assert_eq!((p.kind, p.port), (ProxyKind::Http, 3128));
        assert!(parse_proxy("ssh.proxy", &Value::from("corp-proxy")).is_none());
    }
}
