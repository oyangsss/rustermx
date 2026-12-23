//! Editing a file of the server in a program on this computer.
//!
//! The file is copied to a private folder and opened in an editor; whenever
//! it is saved there, it is sent back. Before that, the file on the server
//! must be the one that was fetched, so nobody else's changes are lost.
//! The local copy is only deleted once the server has everything in it.

use super::transfer::{Access, Io, Stat};
use super::{remote_name, Remote};
use anyhow::{anyhow, bail, Context as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime};

/// Larger files are for downloading, not for a text editor.
pub const MAX_SIZE: u64 = 32 * 1024 * 1024;
/// How often saved files are looked for.
const CHECK_EVERY: Duration = Duration::from_millis(500);
/// Before an upload that failed is tried again by itself.
const RETRY_AFTER: Duration = Duration::from_secs(10);
const LIMIT: Duration = Duration::from_secs(120);

type Hash = [u8; 32];

fn hash(data: &[u8]) -> Hash {
    let mut out = [0; 32];
    out.copy_from_slice(ring::digest::digest(&ring::digest::SHA256, data).as_ref());
    out
}

/// The file on the server as it was last seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Version {
    size: u64,
    mtime: Option<i64>,
}

impl From<&Stat> for Version {
    fn from(s: &Stat) -> Self {
        Self {
            size: s.size,
            mtime: s.mtime,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditState {
    /// Being fetched.
    Opening,
    /// The server has what was saved.
    Synced,
    Uploading,
    /// Someone else changed the file on the server.
    Conflict,
    Failed(String),
}

pub struct RemoteEdit {
    pub id: u64,
    pub tab_id: u64,
    pub remote: String,
    pub local: PathBuf,
    pub state: EditState,
    /// Saves sent to the server so far.
    pub saves: u32,
    version: Option<Version>,
    /// What the server has.
    sent: Option<Hash>,
    /// The local file when it was last read, and when it was last looked at.
    read: Option<(SystemTime, u64)>,
    seen: Option<(SystemTime, u64)>,
    /// Checks in a row that found the file as `seen`.
    steady: u32,
    overwrite: bool,
    retry_at: Option<Instant>,
}

impl RemoteEdit {
    pub fn name(&self) -> &str {
        remote_name(&self.remote)
    }

    /// Is there something saved that the server does not have?
    pub fn is_unsent(&self) -> bool {
        match self.state {
            EditState::Opening => false,
            EditState::Synced => signature(&self.local).is_some_and(|s| Some(s) != self.read),
            _ => true,
        }
    }
}

/// News for the user.
#[derive(Debug, PartialEq)]
pub enum EditEvent {
    /// Fetched: open this file in the editor.
    Open(PathBuf),
    Uploaded {
        tab_id: u64,
        name: String,
    },
    Conflict {
        name: String,
    },
    Failed {
        name: String,
        error: String,
    },
}

enum Done {
    Fetched(anyhow::Result<(Version, Hash)>),
    Sent {
        read: (SystemTime, u64),
        result: anyhow::Result<Sent>,
    },
}

enum Sent {
    Uploaded(Version, Hash),
    /// Saved without a change.
    Same,
    Conflict,
}

pub struct Edits {
    pub items: Vec<RemoteEdit>,
    /// Private folder for the copies.
    root: PathBuf,
    next_id: u64,
    checked: Option<Instant>,
    tx: Sender<(u64, Done)>,
    rx: Receiver<(u64, Done)>,
    repaint: Option<eframe::egui::Context>,
}

fn signature(path: &Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// The name for the local copy: the same, except where this system does not
/// allow it.
fn local_name(remote: &str) -> String {
    let mut name: String = remote_name(remote)
        .chars()
        .map(|c| {
            if c.is_control() || "\\/:*?\"<>|".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    if cfg!(windows) {
        while name.ends_with(['.', ' ']) {
            name.pop();
        }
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

/// A new folder only this user can look into.
fn private_dir(path: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(path)
}

async fn fetch(remote: &Remote, path: &str, local: &Path) -> anyhow::Result<(Version, Hash)> {
    let mut io = Io::open(remote).await?;
    let work = async {
        let stat = io
            .stat(path)
            .await?
            .ok_or_else(|| anyhow!("{path} does not exist"))?;
        if stat.is_dir {
            bail!("{path} is a folder");
        }
        if stat.size > MAX_SIZE {
            bail!("the file is too large to edit here; download it instead");
        }
        let data = io.read_file(path, MAX_SIZE).await?;
        if let Some(dir) = local.parent() {
            private_dir(dir).with_context(|| format!("cannot create {}", dir.display()))?;
        }
        tokio::fs::write(local, &data)
            .await
            .with_context(|| format!("cannot write {}", local.display()))?;
        Ok((Version::from(&stat), hash(&data)))
    };
    let r = tokio::time::timeout(LIMIT, work)
        .await
        .unwrap_or_else(|_| Err(anyhow!("the server did not answer")));
    io.close().await;
    r
}

async fn send(
    remote: &Remote,
    path: &str,
    local: &Path,
    old: Option<Version>,
    sent: Option<Hash>,
    overwrite: bool,
) -> anyhow::Result<Sent> {
    let data = tokio::fs::read(local)
        .await
        .with_context(|| format!("cannot read {}", local.display()))?;
    let new = hash(&data);
    if sent == Some(new) && !overwrite {
        return Ok(Sent::Same);
    }
    let mut io = Io::open(remote).await?;
    let work = async {
        let now = io.stat(path).await?;
        if !overwrite && now.as_ref().map(Version::from) != old {
            return Ok(Sent::Conflict);
        }
        // Written in place: owner, permissions and links stay as they are.
        // If it breaks off, the whole file is sent again.
        io.write_file(path, &data).await?;
        let now = io
            .stat(path)
            .await?
            .ok_or_else(|| anyhow!("the server did not keep {path}"))?;
        if now.size != data.len() as u64 {
            bail!("{path} did not arrive whole");
        }
        Ok(Sent::Uploaded(Version::from(&now), new))
    };
    let r = tokio::time::timeout(LIMIT, work)
        .await
        .unwrap_or_else(|_| Err(anyhow!("the server did not answer")));
    io.close().await;
    r
}

impl Edits {
    pub fn new(root: PathBuf, repaint: Option<eframe::egui::Context>) -> Self {
        let (tx, rx) = channel();
        Self {
            items: Vec::new(),
            root,
            next_id: 1,
            checked: None,
            tx,
            rx,
            repaint,
        }
    }

    /// Starts editing a file. One that is being edited already is only
    /// opened again.
    pub fn open(
        &mut self,
        tab_id: u64,
        path: &str,
        remote: &Remote,
        rt: &tokio::runtime::Handle,
    ) -> Option<EditEvent> {
        if let Some(e) = self
            .items
            .iter()
            .find(|e| e.tab_id == tab_id && e.remote == path)
        {
            return (e.state != EditState::Opening).then(|| EditEvent::Open(e.local.clone()));
        }
        let id = self.next_id;
        self.next_id += 1;
        let folder = uuid::Uuid::new_v4().simple().to_string();
        let local = self.root.join(folder).join(local_name(path));
        self.items.push(RemoteEdit {
            id,
            tab_id,
            remote: path.to_string(),
            local: local.clone(),
            state: EditState::Opening,
            saves: 0,
            version: None,
            sent: None,
            read: None,
            seen: None,
            steady: 0,
            overwrite: false,
            retry_at: None,
        });
        let (path, remote) = (path.to_string(), remote.clone());
        self.spawn(rt, id, async move {
            Done::Fetched(fetch(&remote, &path, &local).await)
        });
        None
    }

    fn spawn(
        &self,
        rt: &tokio::runtime::Handle,
        id: u64,
        work: impl std::future::Future<Output = Done> + Send + 'static,
    ) {
        let (tx, repaint) = (self.tx.clone(), self.repaint.clone());
        rt.spawn(async move {
            let _ = tx.send((id, work.await));
            if let Some(ctx) = repaint {
                ctx.request_repaint();
            }
        });
    }

    /// Takes in results, notices saved files and sends them. Call every
    /// frame; it asks for the next one while files are being edited.
    pub fn poll(
        &mut self,
        rt: &tokio::runtime::Handle,
        access: impl Fn(u64) -> Access,
    ) -> Vec<EditEvent> {
        let mut out = Vec::new();
        while let Ok((id, done)) = self.rx.try_recv() {
            let Some(i) = self.items.iter().position(|e| e.id == id) else {
                continue;
            };
            let e = &mut self.items[i];
            match done {
                Done::Fetched(Ok((version, sent))) => {
                    e.version = Some(version);
                    e.sent = Some(sent);
                    e.read = signature(&e.local);
                    e.seen = e.read;
                    e.state = EditState::Synced;
                    out.push(EditEvent::Open(e.local.clone()));
                }
                Done::Fetched(Err(error)) => {
                    out.push(EditEvent::Failed {
                        name: e.name().to_string(),
                        error: format!("{error:#}"),
                    });
                    let e = self.items.remove(i);
                    delete_copy(&e.local);
                }
                Done::Sent { read, result } => match result {
                    Ok(Sent::Uploaded(version, hash)) => {
                        e.version = Some(version);
                        e.sent = Some(hash);
                        e.read = Some(read);
                        e.overwrite = false;
                        e.saves += 1;
                        e.state = EditState::Synced;
                        out.push(EditEvent::Uploaded {
                            tab_id: e.tab_id,
                            name: e.name().to_string(),
                        });
                    }
                    Ok(Sent::Same) => {
                        e.read = Some(read);
                        e.state = EditState::Synced;
                    }
                    Ok(Sent::Conflict) => {
                        e.state = EditState::Conflict;
                        out.push(EditEvent::Conflict {
                            name: e.name().to_string(),
                        });
                    }
                    Err(error) => {
                        let error = format!("{error:#}");
                        // Said once, not with every attempt.
                        if e.retry_at.is_none() {
                            out.push(EditEvent::Failed {
                                name: e.name().to_string(),
                                error: error.clone(),
                            });
                        }
                        e.state = EditState::Failed(error);
                        e.retry_at = Some(Instant::now() + RETRY_AFTER);
                    }
                },
            }
        }
        if self.items.is_empty() {
            return out;
        }
        let now = Instant::now();
        if self
            .checked
            .is_none_or(|t| now.duration_since(t) >= CHECK_EVERY)
        {
            self.checked = Some(now);
            for i in 0..self.items.len() {
                self.check(i, now, rt, &access);
            }
        }
        if let Some(ctx) = &self.repaint {
            ctx.request_repaint_after(CHECK_EVERY);
        }
        out
    }

    fn check(
        &mut self,
        i: usize,
        now: Instant,
        rt: &tokio::runtime::Handle,
        access: &impl Fn(u64) -> Access,
    ) {
        let e = &mut self.items[i];
        // Editors may replace the file: it can be missing for a moment.
        let Some(sig) = signature(&e.local) else {
            e.steady = 0;
            return;
        };
        if e.seen == Some(sig) {
            e.steady += 1;
        } else {
            e.seen = Some(sig);
            e.steady = 0;
        }
        let due = match e.state {
            EditState::Synced => {
                e.retry_at = None;
                Some(sig) != e.read
            }
            EditState::Failed(_) => e.retry_at.is_none_or(|t| now >= t),
            EditState::Conflict => e.overwrite,
            EditState::Opening | EditState::Uploading => false,
        };
        // Not while it is being written; an empty file may be the start of
        // that, so it gets longer.
        if !due || e.steady < if sig.1 == 0 { 4 } else { 1 } {
            return;
        }
        let Access::Ready(remote) = access(e.tab_id) else {
            return;
        };
        e.state = EditState::Uploading;
        let (id, path, local) = (e.id, e.remote.clone(), e.local.clone());
        let (version, sent, overwrite) = (e.version, e.sent, e.overwrite);
        self.spawn(rt, id, async move {
            let result = send(&remote, &path, &local, version, sent, overwrite).await;
            Done::Sent { read: sig, result }
        });
    }

    /// The user decided a conflict: this version replaces the server's.
    pub fn overwrite(&mut self, id: u64) {
        if let Some(e) = self.items.iter_mut().find(|e| e.id == id) {
            e.overwrite = true;
        }
    }

    /// Tries a failed upload again now.
    pub fn retry(&mut self, id: u64) {
        if let Some(e) = self.items.iter_mut().find(|e| e.id == id) {
            e.retry_at = None;
        }
    }

    /// Stops watching a file. The copy is deleted, unless it holds something
    /// the server does not have; then its path is returned.
    pub fn stop(&mut self, id: u64) -> Option<PathBuf> {
        let i = self.items.iter().position(|e| e.id == id)?;
        let e = self.items.remove(i);
        if e.is_unsent() {
            return Some(e.local);
        }
        delete_copy(&e.local);
        None
    }

    /// Files of this tab.
    pub fn of_tab(&self, tab_id: u64) -> Vec<u64> {
        let of = self.items.iter().filter(|e| e.tab_id == tab_id);
        of.map(|e| e.id).collect()
    }

    /// Copies left by an earlier run (a crash, or changes that could not be
    /// sent): their folder, if there are any.
    pub fn left_behind(&self) -> Option<PathBuf> {
        let mut entries = std::fs::read_dir(&self.root).ok()?;
        entries.next().map(|_| self.root.clone())
    }
}

/// Deletes a copy and its own folder (not if something else is in there,
/// such as an editor's backup).
fn delete_copy(local: &Path) {
    let _ = std::fs::remove_file(local);
    if let Some(dir) = local.parent() {
        let _ = std::fs::remove_dir(dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_keep_their_name_where_possible() {
        assert_eq!(local_name("/etc/nginx/nginx.conf"), "nginx.conf");
        assert_eq!(local_name("/srv/.env"), ".env");
        assert_eq!(local_name("/a/we:ird?.txt"), "we_ird_.txt");
        assert_eq!(local_name("/a/.."), "file");
        if cfg!(windows) {
            assert_eq!(local_name("/a/con.txt"), "_con.txt");
            assert_eq!(local_name("/a/x."), "x");
        }
    }
}
