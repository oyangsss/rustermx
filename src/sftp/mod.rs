//! File-system access for the file manager: local directories (std::fs) and
//! remote ones over SFTP or FTP/FTPS ([`Remote`]), both presented as [`Entry`] lists, plus the
//! transfer queue.
//!
//! Remote paths are server paths: `/`-separated strings, kept as received
//! from the server (never converted to a local `Path`).

pub mod edit;
mod resume;
pub mod transfer;

use crate::terminal::session::Sftp;
use anyhow::{anyhow, Context as _};
use std::path::{Path, PathBuf};

/// One row of a directory listing.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    /// Seconds since the Unix epoch.
    pub mtime: Option<i64>,
    /// Unix permission bits (remote only).
    pub perms: Option<u32>,
    /// Hidden by a file attribute (Windows); dot files are hidden too.
    pub hidden: bool,
}

impl Entry {
    pub fn is_hidden(&self) -> bool {
        self.hidden || self.name.starts_with('.')
    }
}

// ----- remote paths ---------------------------------------------------------

pub fn remote_join(dir: &str, name: &str) -> String {
    if dir.is_empty() || dir == "." {
        name.to_string()
    } else if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// Parent of a remote path (`/` stays `/`).
pub fn remote_parent(path: &str) -> String {
    if path.starts_with('/') && path.trim_matches('/').is_empty() {
        return "/".into();
    }
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(0) => "/".into(),
        Some(i) => trimmed[..i].into(),
        None => ".".into(),
    }
}

/// Last component of a remote path.
pub fn remote_name(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path)
}

/// May a server's listing contain this name? Anything else is an attempt to
/// lead a download or a deletion somewhere else.
pub(crate) fn is_entry_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0'])
}

/// The name for a local copy of a remote file: the same, except where this
/// system does not allow it. Always a single path component.
pub fn local_name(remote: &str) -> String {
    let refused = |c: char| match c {
        '/' | '\0' => true,
        _ => cfg!(windows) && (c.is_control() || "\\:*?\"<>|".contains(c)),
    };
    let mut name = remote_name(remote).replace(refused, "_");
    if cfg!(windows) {
        name.truncate(name.trim_end_matches(['.', ' ']).len());
        let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
        let device = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
            || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4);
        if device {
            name.insert(0, '_');
        }
    }
    if name.is_empty() || name == "." || name == ".." {
        name = "file".into();
    }
    name
}

/// `rwxr-xr-x` from permission bits.
pub fn perms_string(mode: u32) -> String {
    const CHARS: [char; 3] = ['r', 'w', 'x'];
    (0..9)
        .map(|i| {
            if mode & (1 << (8 - i)) != 0 {
                CHARS[i % 3]
            } else {
                '-'
            }
        })
        .collect()
}

/// A name the user typed for a new file or folder: one path component.
pub fn valid_name(name: &str) -> Result<&str, String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("The name is empty.".into());
    }
    if n == "." || n == ".." || n.contains('/') || (cfg!(windows) && n.contains('\\')) {
        return Err("Use a single name without slashes.".into());
    }
    Ok(n)
}

// ----- remote operations ------------------------------------------------------

/// A remote file system: SFTP on an SSH connection, or an FTP/FTPS server.
#[derive(Clone)]
pub enum Remote {
    Sftp(Sftp),
    Ftp(crate::ftp::FtpClient),
}

impl std::fmt::Debug for Remote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Remote::Sftp(_) => f.write_str("Remote::Sftp"),
            Remote::Ftp(c) => write!(f, "Remote::Ftp({c:?})"),
        }
    }
}

impl Remote {
    /// Tells this connection from the one before a reconnect.
    pub(crate) fn id(&self) -> usize {
        match self {
            Remote::Sftp(s) => std::sync::Arc::as_ptr(s) as usize,
            Remote::Ftp(c) => c.id(),
        }
    }

    /// Short protocol name for messages ("SFTP", "FTP", "FTPS").
    pub fn label(&self) -> &'static str {
        match self {
            Remote::Sftp(_) => "SFTP",
            Remote::Ftp(c) if c.config().security == crate::ftp::Security::None => "FTP",
            Remote::Ftp(_) => "FTPS",
        }
    }
}

/// Resolves `path` to an absolute path on the server (`.` → home).
pub async fn remote_canonical(remote: &Remote, path: &str) -> anyhow::Result<String> {
    match remote {
        Remote::Sftp(s) => sftp_canonical(s, path).await,
        Remote::Ftp(c) => c.canonical(path).await,
    }
}

pub async fn list_remote(remote: &Remote, dir: &str) -> anyhow::Result<Vec<Entry>> {
    match remote {
        Remote::Sftp(s) => sftp_list(s, dir).await,
        Remote::Ftp(c) => c.list(dir).await,
    }
}

pub async fn remote_mkdir(remote: &Remote, path: &str) -> anyhow::Result<()> {
    match remote {
        Remote::Sftp(s) => sftp_mkdir(s, path).await,
        Remote::Ftp(c) => c.mkdir(path).await,
    }
}

pub async fn remote_rename(remote: &Remote, from: &str, to: &str) -> anyhow::Result<()> {
    match remote {
        Remote::Sftp(s) => sftp_rename(s, from, to).await,
        Remote::Ftp(c) => c.rename(from, to).await,
    }
}

pub async fn remote_chmod(remote: &Remote, path: &str, mode: u32) -> anyhow::Result<()> {
    match remote {
        Remote::Sftp(s) => sftp_chmod(s, path, mode).await,
        Remote::Ftp(c) => c.chmod(path, mode).await,
    }
}

/// Deletes a file, or a folder with everything in it.
pub async fn remote_remove(remote: &Remote, path: &str) -> anyhow::Result<()> {
    match remote {
        Remote::Sftp(s) => sftp_remove(s, path).await,
        Remote::Ftp(c) => c.remove(path).await,
    }
}

fn sftp_err(e: russh_sftp::client::error::Error) -> anyhow::Error {
    anyhow!("{e}")
}

async fn sftp_canonical(sftp: &Sftp, path: &str) -> anyhow::Result<String> {
    let p = if path.trim().is_empty() { "." } else { path };
    sftp.canonicalize(p)
        .await
        .map(|s| s.to_string())
        .map_err(sftp_err)
        .with_context(|| format!("cannot open {p}"))
}

pub(crate) async fn sftp_list(sftp: &Sftp, dir: &str) -> anyhow::Result<Vec<Entry>> {
    let rd = sftp
        .read_dir(dir)
        .await
        .map_err(sftp_err)
        .with_context(|| format!("cannot list {dir}"))?;
    let mut out = Vec::new();
    for e in rd {
        let name = e.file_name().to_string();
        if !is_entry_name(&name) {
            if name != "." && name != ".." {
                tracing::warn!("the server listed an invalid name; it is left out");
            }
            continue;
        }
        let meta = e.metadata();
        let ft = meta.file_type();
        let is_link = ft.is_symlink();
        let mut is_dir = ft.is_dir();
        let mut size = meta.size.unwrap_or(0);
        if is_link {
            // Follow the link so links to folders can be opened.
            if let Ok(target) = sftp.metadata(remote_join(dir, &name)).await {
                is_dir = target.file_type().is_dir();
                size = target.size.unwrap_or(0);
            }
        }
        out.push(Entry {
            name,
            is_dir,
            is_link,
            size: if is_dir { 0 } else { size },
            mtime: meta.mtime.map(i64::from),
            perms: meta.permissions.map(|p| p & 0o7777),
            hidden: false,
        });
    }
    Ok(out)
}

pub(crate) async fn sftp_mkdir(sftp: &Sftp, path: &str) -> anyhow::Result<()> {
    sftp.create_dir(path)
        .await
        .map_err(sftp_err)
        .with_context(|| format!("cannot create {path}"))
}

async fn sftp_rename(sftp: &Sftp, from: &str, to: &str) -> anyhow::Result<()> {
    sftp.rename(from, to)
        .await
        .map_err(sftp_err)
        .with_context(|| format!("cannot rename {from}"))
}

pub(crate) async fn sftp_chmod(sftp: &Sftp, path: &str, mode: u32) -> anyhow::Result<()> {
    let mut attrs = russh_sftp::protocol::FileAttributes::empty();
    attrs.permissions = Some(mode & 0o7777);
    sftp.set_metadata(path, attrs)
        .await
        .map_err(sftp_err)
        .with_context(|| format!("cannot change permissions of {path}"))
}

/// Deletes a file, or a folder with everything in it. Symbolic links are
/// removed, never followed.
async fn sftp_remove(sftp: &Sftp, path: &str) -> anyhow::Result<()> {
    let meta = sftp
        .symlink_metadata(path)
        .await
        .map_err(sftp_err)
        .with_context(|| format!("cannot delete {path}"))?;
    if !meta.file_type().is_dir() {
        return sftp
            .remove_file(path)
            .await
            .map_err(sftp_err)
            .with_context(|| format!("cannot delete {path}"));
    }
    // Iterative post-order walk: no recursion in async code.
    let mut stack = vec![(path.to_string(), false)];
    while let Some((dir, visited)) = stack.pop() {
        if visited {
            sftp.remove_dir(&dir)
                .await
                .map_err(sftp_err)
                .with_context(|| format!("cannot delete {dir}"))?;
            continue;
        }
        stack.push((dir.clone(), true));
        let rd = sftp
            .read_dir(&dir)
            .await
            .map_err(sftp_err)
            .with_context(|| format!("cannot list {dir}"))?;
        for e in rd {
            let name = e.file_name().to_string();
            if name == "." || name == ".." {
                continue;
            }
            let child = remote_join(&dir, &name);
            if e.metadata().file_type().is_dir() {
                stack.push((child, false));
            } else {
                sftp.remove_file(&child)
                    .await
                    .map_err(sftp_err)
                    .with_context(|| format!("cannot delete {child}"))?;
            }
        }
    }
    Ok(())
}

// ----- local ------------------------------------------------------------------

/// The user's home folder (falls back to the current directory).
pub fn home_dir() -> PathBuf {
    directories::BaseDirs::new()
        .map(|d| d.home_dir().to_path_buf())
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// The pseudo-folder listing drives on Windows (empty path).
pub const DRIVES: &str = "";

#[cfg(windows)]
fn list_drives() -> Vec<Entry> {
    (b'A'..=b'Z')
        .map(|l| format!("{}:\\", l as char))
        .filter(|d| Path::new(d).exists())
        .map(|d| Entry {
            name: d,
            is_dir: true,
            is_link: false,
            size: 0,
            mtime: None,
            perms: None,
            hidden: false,
        })
        .collect()
}

/// Parent of a local folder; on Windows the parent of a drive root is the
/// drive list ([`DRIVES`]).
pub fn local_parent(path: &str) -> Option<String> {
    if path == DRIVES {
        return None;
    }
    match Path::new(path).parent() {
        Some(p) => Some(p.to_string_lossy().into_owned()),
        None if cfg!(windows) => Some(DRIVES.into()),
        None => None,
    }
}

pub fn local_join(dir: &str, name: &str) -> PathBuf {
    if dir == DRIVES {
        PathBuf::from(name)
    } else {
        Path::new(dir).join(name)
    }
}

pub fn list_local(dir: &str) -> anyhow::Result<Vec<Entry>> {
    #[cfg(windows)]
    if dir == DRIVES {
        return Ok(list_drives());
    }
    let rd = std::fs::read_dir(dir).with_context(|| format!("cannot list {dir}"))?;
    let mut out = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(ft) = e.file_type() else { continue };
        let is_link = ft.is_symlink();
        // `metadata` follows links, so links to folders open as folders.
        let meta = std::fs::metadata(e.path()).ok();
        let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
        let mtime = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64);
        #[cfg(windows)]
        let hidden_attr = {
            use std::os::windows::fs::MetadataExt;
            meta.as_ref()
                .is_some_and(|m| m.file_attributes() & 0x2 != 0)
        };
        #[cfg(not(windows))]
        let hidden_attr = false;
        out.push(Entry {
            name,
            is_dir,
            is_link,
            size: meta.as_ref().filter(|m| m.is_file()).map_or(0, |m| m.len()),
            mtime,
            perms: None,
            hidden: hidden_attr,
        });
    }
    Ok(out)
}

/// Deletes a local file or folder (recursively). Permanent.
pub fn local_remove(path: &Path) -> anyhow::Result<()> {
    let meta = std::fs::symlink_metadata(path)
        .with_context(|| format!("cannot delete {}", path.display()))?;
    if meta.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
    .with_context(|| format!("cannot delete {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_path_helpers() {
        assert_eq!(remote_join("/home/a", "b"), "/home/a/b");
        assert_eq!(remote_join("/", "b"), "/b");
        assert_eq!(remote_parent("/home/a/"), "/home");
        assert_eq!(remote_parent("/home"), "/");
        assert_eq!(remote_parent("/"), "/");
        assert_eq!(remote_name("/home/a/file.txt"), "file.txt");
    }

    #[test]
    fn permission_strings() {
        assert_eq!(perms_string(0o755), "rwxr-xr-x");
        assert_eq!(perms_string(0o640), "rw-r-----");
    }

    #[test]
    fn names_must_be_single_components() {
        assert_eq!(local_name("/etc/nginx/nginx.conf"), "nginx.conf");
        assert_eq!(local_name("/srv/.env"), ".env");
        assert_eq!(local_name("/a/.."), "file");
        if cfg!(windows) {
            assert_eq!(local_name("/a/we:ird?.txt"), "we_ird_.txt");
            assert_eq!(local_name("/a/con.txt"), "_con.txt");
            assert_eq!(local_name("/a/x."), "x");
            assert_eq!(local_name(r"/a/..\..\x.bat"), ".._.._x.bat");
            assert_eq!(local_name(r"/a/C:\x"), "C__x");
        } else {
            assert_eq!(local_name("/a/we:ird?.txt"), "we:ird?.txt");
        }
        for bad in ["", ".", "..", "../x", "a/b", "/etc", "a\0"] {
            assert!(!is_entry_name(bad), "{bad:?}");
        }
        assert!(is_entry_name("..a") && is_entry_name("a b"));
        assert!(valid_name("ok.txt").is_ok());
        assert!(valid_name("  ").is_err());
        assert!(valid_name("a/b").is_err());
        assert!(valid_name("..").is_err());
    }
}
