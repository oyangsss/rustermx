//! Termius host lists as CSV.
//!
//! Termius encrypts its own data and has no export of hosts to a file, so
//! this reads the CSV of Termius' import template
//! (`Groups,Label,Tags,Hostname/IP,Protocol,Port,Username,Password`), which
//! is also what the export tools for Termius write. Columns are found by
//! their name, in any order, so host lists of other programs work too as long
//! as the first line names a host column.
//!
//! **Passwords and passphrases in the file are never imported**, only the
//! fact that there was one.

use super::mobaxterm::decode;
use super::windterm::{ImportItem, WindTermImport};
use crate::core::session::{normalize_group, AuthMethod, CredentialState, Protocol, SessionConfig};
use std::path::{Path, PathBuf};

const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum TermiusError {
    #[error("could not read {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("{0} is too large to be a host list")]
    TooLarge(String),
    #[error(
        "{0} is not a host list: the first line must name the columns, for example \
         Groups,Label,Tags,Hostname/IP,Protocol,Port,Username"
    )]
    NoHeader(String),
    #[error("{0} contains no hosts")]
    NoHosts(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Column {
    Group,
    Label,
    Tags,
    Host,
    Protocol,
    Port,
    User,
    Secret,
    Key,
    Notes,
}

fn column(name: &str) -> Option<Column> {
    let key: String = name
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    Some(match key.as_str() {
        "groups" | "group" | "folder" | "folders" | "path" => Column::Group,
        "label" | "name" | "title" | "alias" => Column::Label,
        "tags" | "tag" => Column::Tags,
        "hostnameip" | "hostname" | "host" | "address" | "ip" | "ipaddress" | "server" => {
            Column::Host
        }
        "protocol" | "type" => Column::Protocol,
        "port" | "sshport" => Column::Port,
        "username" | "user" | "login" => Column::User,
        "password" | "passphrase" | "keypassphrase" | "sshkeypassphrase" => Column::Secret,
        "key" | "keyfile" | "keypath" | "sshkey" | "privatekey" | "identityfile" => Column::Key,
        "notes" | "note" | "comment" | "comments" | "description" => Column::Notes,
        _ => return None,
    })
}

/// Records of a CSV text. Quoted fields may contain separators, line breaks
/// and doubled quotes.
fn records(text: &str, separator: char) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                field.push('"');
            }
            '"' if quoted => quoted = false,
            '"' if field.trim().is_empty() => {
                field.clear();
                quoted = true;
            }
            c if quoted => field.push(c),
            c if c == separator => row.push(std::mem::take(&mut field)),
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' | '\r' => {
                row.push(std::mem::take(&mut field));
                out.push(std::mem::take(&mut row));
            }
            c => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        out.push(row);
    }
    out.retain(|r| r.iter().any(|f| !f.trim().is_empty()));
    out
}

/// Separator and columns of the first line, if it names a host column.
fn header(text: &str) -> Option<(char, Vec<Option<Column>>)> {
    let first = text.lines().find(|l| !l.trim().is_empty())?;
    [',', ';', '\t'].into_iter().find_map(|sep| {
        let names = records(first, sep).into_iter().next()?;
        let columns: Vec<_> = names.iter().map(|n| column(n)).collect();
        let named = columns.iter().flatten().count();
        (named > 1 && columns.contains(&Some(Column::Host))).then_some((sep, columns))
    })
}

/// `true` if the first line names the columns of a host list.
pub fn looks_like_csv(text: &str) -> bool {
    header(text).is_some()
}

pub fn load(path: &Path) -> Result<WindTermImport, TermiusError> {
    let shown = path.display().to_string();
    let io = |source| TermiusError::Io {
        path: shown.clone(),
        source,
    };
    if std::fs::metadata(path).map_err(io)?.len() > MAX_FILE_BYTES {
        return Err(TermiusError::TooLarge(shown));
    }
    let bytes = zeroize::Zeroizing::new(std::fs::read(path).map_err(io)?);
    let text = zeroize::Zeroizing::new(decode(&bytes));
    let mut import = parse(&text, &shown)?;
    import.files = vec![path.to_path_buf()];
    Ok(import)
}

/// `name` is used in messages.
pub fn parse(text: &str, name: &str) -> Result<WindTermImport, TermiusError> {
    let (sep, columns) = header(text).ok_or_else(|| TermiusError::NoHeader(name.to_string()))?;
    let mut out = WindTermImport::default();
    for row in records(text, sep).into_iter().skip(1) {
        let get = |c: Column| {
            columns
                .iter()
                .zip(&row)
                .filter(|(k, _)| **k == Some(c))
                .map(|(_, v)| v.trim())
                .find(|v| !v.is_empty())
                .unwrap_or_default()
        };
        match convert(get) {
            Some(item) => out.items.push(item),
            None => out.malformed += 1,
        }
    }
    if out.items.is_empty() {
        return Err(TermiusError::NoHosts(name.to_string()));
    }
    Ok(out)
}

/// Splits `user@host:port`; the port only if the address is not plain IPv6.
fn split_host(raw: &str) -> (Option<&str>, &str, Option<u16>) {
    let raw = raw.split_once("://").map_or(raw, |(_, r)| r);
    let raw = raw.trim_end_matches('/');
    let (user, rest) = match raw.rsplit_once('@') {
        Some((u, r)) => (Some(u), r),
        None => (None, raw),
    };
    if let Some((h, p)) = rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
        return (user, h, p.strip_prefix(':').and_then(|p| p.parse().ok()));
    }
    match rest.split_once(':') {
        Some((h, p)) if p.parse::<u16>().is_ok() => (user, h, p.parse().ok()),
        _ => (user, rest, None),
    }
}

fn convert<'a>(get: impl Fn(Column) -> &'a str) -> Option<ImportItem> {
    let (user, host, host_port) = split_host(get(Column::Host));
    if host.is_empty() {
        return None;
    }
    let mut review = Vec::new();
    let source = get(Column::Protocol);
    // A host can have several protocols ("ssh, telnet").
    let names: Vec<String> = source
        .split([',', ';', '/', '|', ' '])
        .map(|p| p.trim().to_ascii_lowercase())
        .filter(|p| !p.is_empty())
        .collect();
    let has = |n: &str| names.iter().any(|p| p == n);
    let mut unsupported = None;
    let protocol = if names.is_empty() || has("ssh") || has("ssh2") {
        Protocol::Ssh
    } else if has("mosh") {
        review.push("Mosh is not supported; the session uses SSH.".into());
        Protocol::Ssh
    } else if has("sftp") {
        Protocol::Sftp
    } else if has("ftps") {
        Protocol::FtpsExplicit
    } else if has("ftp") {
        Protocol::Ftp
    } else {
        unsupported = Some(format!("\"{source}\" is not supported by RustermX"));
        Protocol::Ssh
    };

    let label = get(Column::Label);
    let mut s = SessionConfig::new(if label.is_empty() { host } else { label }, protocol);
    s.host = host.to_string();
    s.username = match get(Column::User) {
        "" => user.unwrap_or_default().to_string(),
        u => u.to_string(),
    };
    match get(Column::Port) {
        "" => s.port = host_port.unwrap_or(s.port),
        p => match p.parse::<u16>() {
            Ok(n) if n > 0 => s.port = n,
            _ => review.push(format!(
                "The port \"{p}\" is not valid; {} is used.",
                s.port
            )),
        },
    }
    let group: Vec<&str> = get(Column::Group)
        .split(['/', '\\'])
        .map(str::trim)
        .filter(|g| !g.is_empty())
        .collect();
    s.group = normalize_group(&group.join("/"));
    s.tags = get(Column::Tags)
        .split([',', ';'])
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect();
    s.tags.push("termius".into());
    s.notes = get(Column::Notes).to_string();

    let mut credentials_dropped = !get(Column::Secret).is_empty();
    match get(Column::Key) {
        "" => {}
        // The key itself, not its file: a secret.
        k if k.contains("-----BEGIN") || k.contains('\n') => {
            credentials_dropped = true;
            review.push(
                "The file holds the private key itself, which is not imported; choose a key file \
                 in the session."
                    .into(),
            );
        }
        k if k.contains(['/', '\\']) => {
            let path = PathBuf::from(k);
            if !path.is_file() {
                review.push(format!("The key file {k} does not exist."));
            }
            s.auth = AuthMethod::PublicKey;
            s.private_key_path = Some(path);
        }
        k => review.push(format!(
            "It used the key \"{k}\" in Termius; choose its file in the session."
        )),
    }
    if credentials_dropped {
        s.credential = CredentialState::RequiresInput;
    }
    Some(ImportItem {
        session: s,
        source_protocol: source.to_string(),
        unsupported,
        review,
        credentials_dropped,
        duplicate_of: None,
        duplicate_in_file: false,
        jump_ref: None,
        selected: false,
        edited: false,
    })
}
