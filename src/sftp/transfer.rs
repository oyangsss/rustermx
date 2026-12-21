//! The transfer queue: uploads and downloads (files or whole folders) run on
//! the network runtime, at most `limit` at a time, with progress, cancel and
//! retry.
//!
//! The queue lives on the UI thread. A job does not keep a connection: it asks
//! for its tab's current SFTP session or FTP client when it starts (FTP jobs
//! then open a connection of their own), so "Retry" after a
//! reconnect uses the new connection.

use super::{remote_join, Entry, Remote};
use crate::ftp::FtpConn;
use crate::terminal::session::Sftp;
use anyhow::{anyhow, bail, Context as _};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Bytes per read/write. Large enough to keep SFTP pipelines busy, small
/// enough for responsive cancel and progress.
const CHUNK: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Upload,
    Download,
}

#[derive(Debug, Clone, PartialEq)]
pub enum JobState {
    Queued,
    Running,
    Done,
    Failed(String),
    Cancelled,
}

impl JobState {
    pub fn is_active(&self) -> bool {
        matches!(self, JobState::Queued | JobState::Running)
    }
}

/// Shared between the job task and the UI.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub files_done: AtomicU64,
    pub files_total: AtomicU64,
    /// File being transferred (relative to the job root).
    pub current: Mutex<String>,
}

pub struct Job {
    pub id: u64,
    /// Tab whose connection is used (and whose panes refresh afterwards).
    pub tab_id: u64,
    pub direction: Direction,
    pub local: PathBuf,
    pub remote: String,
    pub is_dir: bool,
    pub state: JobState,
    pub progress: Arc<Progress>,
    cancel: Arc<AtomicBool>,
    pub started: Option<Instant>,
    pub finished: Option<Instant>,
}

impl Job {
    /// The name the item gets at its destination (it may have been renamed
    /// to avoid a conflict).
    pub fn name(&self) -> String {
        match self.direction {
            Direction::Upload => super::remote_name(&self.remote).to_string(),
            Direction::Download => self
                .local
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| self.local.display().to_string()),
        }
    }

    /// Where the item ends up: the local path of a download, the remote path
    /// of an upload.
    pub fn destination(&self) -> String {
        match self.direction {
            Direction::Upload => self.remote.clone(),
            Direction::Download => self.local.display().to_string(),
        }
    }

    /// Estimated time left while running, from the average speed so far.
    pub fn eta(&self) -> Option<std::time::Duration> {
        if self.state != JobState::Running {
            return None;
        }
        let speed = self.speed().filter(|s| *s > 0.0)?;
        let total = self.progress.total.load(Ordering::Relaxed);
        let done = self.progress.done.load(Ordering::Relaxed);
        (total > done).then(|| std::time::Duration::from_secs_f64((total - done) as f64 / speed))
    }

    /// Average speed in bytes/s while running or after finishing.
    pub fn speed(&self) -> Option<f64> {
        let start = self.started?;
        let end = self.finished.unwrap_or_else(Instant::now);
        let secs = end.duration_since(start).as_secs_f64();
        (secs > 0.2).then(|| self.progress.done.load(Ordering::Relaxed) as f64 / secs)
    }
}

/// A finished job, reported once so the panes of its tab can refresh.
pub struct Finished {
    pub tab_id: u64,
    pub id: u64,
    /// The local side (for a download: the file or folder that was saved).
    pub local: PathBuf,
    pub remote: String,
    pub direction: Direction,
    pub ok: bool,
    pub cancelled: bool,
    pub message: String,
}

pub struct TransferQueue {
    pub jobs: VecDeque<Job>,
    next_id: u64,
    tx: Sender<(u64, Result<(), String>)>,
    rx: Receiver<(u64, Result<(), String>)>,
    repaint: Option<eframe::egui::Context>,
}

impl TransferQueue {
    pub fn new(repaint: Option<eframe::egui::Context>) -> Self {
        let (tx, rx) = channel();
        Self {
            jobs: VecDeque::new(),
            next_id: 1,
            tx,
            rx,
            repaint,
        }
    }

    pub fn add(
        &mut self,
        tab_id: u64,
        direction: Direction,
        local: PathBuf,
        remote: String,
        is_dir: bool,
    ) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.jobs.push_back(Job {
            id,
            tab_id,
            direction,
            local,
            remote,
            is_dir,
            state: JobState::Queued,
            progress: Arc::default(),
            cancel: Arc::default(),
            started: None,
            finished: None,
        });
        id
    }

    pub fn running(&self) -> usize {
        self.jobs
            .iter()
            .filter(|j| j.state == JobState::Running)
            .count()
    }

    /// (active uploads, active downloads), queued included.
    pub fn active_counts(&self) -> (usize, usize) {
        let active = |d| {
            self.jobs
                .iter()
                .filter(|j| j.direction == d && j.state.is_active())
                .count()
        };
        (active(Direction::Upload), active(Direction::Download))
    }

    /// Starts queued jobs while fewer than `limit` run. `remote_for` gives a
    /// tab's current SFTP or FTP access.
    pub fn pump(
        &mut self,
        limit: usize,
        rt: &tokio::runtime::Handle,
        remote_for: impl Fn(u64) -> Option<Remote>,
    ) {
        let mut running = self.running();
        for job in self.jobs.iter_mut() {
            if running >= limit.max(1) {
                break;
            }
            if job.state != JobState::Queued {
                continue;
            }
            let Some(remote) = remote_for(job.tab_id) else {
                job.state = JobState::Failed("not connected".into());
                job.finished = Some(Instant::now());
                continue;
            };
            job.state = JobState::Running;
            job.started = Some(Instant::now());
            job.finished = None;
            running += 1;
            let (id, tx, repaint) = (job.id, self.tx.clone(), self.repaint.clone());
            let spec = JobSpec {
                direction: job.direction,
                local: job.local.clone(),
                remote: job.remote.clone(),
                progress: job.progress.clone(),
                cancel: job.cancel.clone(),
                repaint: repaint.clone(),
            };
            rt.spawn(async move {
                let r = run(&remote, &spec).await.map_err(|e| format!("{e:#}"));
                let _ = tx.send((id, r));
                if let Some(ctx) = repaint {
                    ctx.request_repaint();
                }
            });
        }
    }

    /// Collects finished jobs. Call every frame.
    pub fn poll(&mut self) -> Vec<Finished> {
        let mut out = Vec::new();
        while let Ok((id, r)) = self.rx.try_recv() {
            let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) else {
                continue;
            };
            job.finished = Some(Instant::now());
            let cancelled = job.cancel.load(Ordering::Relaxed);
            job.state = match &r {
                Ok(()) => JobState::Done,
                Err(_) if cancelled => JobState::Cancelled,
                Err(e) => JobState::Failed(e.clone()),
            };
            out.push(Finished {
                tab_id: job.tab_id,
                id: job.id,
                local: job.local.clone(),
                remote: job.remote.clone(),
                direction: job.direction,
                ok: r.is_ok(),
                cancelled,
                message: match &job.state {
                    JobState::Failed(e) => format!("{} failed: {e}", job.name()),
                    _ => job.name(),
                },
            });
        }
        out
    }

    pub fn cancel(&mut self, id: u64) {
        if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
            job.cancel.store(true, Ordering::Relaxed);
            if job.state == JobState::Queued {
                job.state = JobState::Cancelled;
                job.finished = Some(Instant::now());
            }
        }
    }

    pub fn cancel_all(&mut self) {
        let ids: Vec<u64> = self
            .jobs
            .iter()
            .filter(|j| j.state.is_active())
            .map(|j| j.id)
            .collect();
        for id in ids {
            self.cancel(id);
        }
    }

    /// Puts a failed or cancelled job back in the queue, from the start.
    pub fn retry(&mut self, id: u64) {
        if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
            if matches!(job.state, JobState::Failed(_) | JobState::Cancelled) {
                job.state = JobState::Queued;
                job.progress = Arc::default();
                job.cancel = Arc::default();
                job.started = None;
                job.finished = None;
            }
        }
    }

    pub fn remove(&mut self, id: u64) {
        self.jobs.retain(|j| j.id != id || j.state.is_active());
    }

    pub fn clear_finished(&mut self) {
        self.jobs.retain(|j| j.state.is_active());
    }

    /// Cancels the jobs of a tab that is closing.
    pub fn cancel_tab(&mut self, tab_id: u64) {
        let ids: Vec<u64> = self
            .jobs
            .iter()
            .filter(|j| j.tab_id == tab_id && j.state.is_active())
            .map(|j| j.id)
            .collect();
        for id in ids {
            self.cancel(id);
        }
    }
}

// ----- job execution ------------------------------------------------------------

pub struct JobSpec {
    pub direction: Direction,
    pub local: PathBuf,
    pub remote: String,
    pub progress: Arc<Progress>,
    pub cancel: Arc<AtomicBool>,
    pub repaint: Option<eframe::egui::Context>,
}

impl JobSpec {
    /// A standalone job (tests, scripts): no UI repaint.
    pub fn new(direction: Direction, local: PathBuf, remote: String) -> Self {
        Self {
            direction,
            local,
            remote,
            progress: Arc::default(),
            cancel: Arc::default(),
            repaint: None,
        }
    }

    fn check_cancel(&self) -> anyhow::Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            bail!("cancelled");
        }
        Ok(())
    }

    fn set_current(&self, s: &str) {
        if let Ok(mut c) = self.progress.current.lock() {
            *c = s.to_string();
        }
    }

    fn add_done(&self, n: u64) {
        self.progress.done.fetch_add(n, Ordering::Relaxed);
        // Repaints are coalesced by egui; this keeps progress bars moving.
        if let Some(ctx) = &self.repaint {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
}

/// One item of an expanded job: a folder to create or a file to copy.
struct Item {
    rel: String,
    is_dir: bool,
    size: u64,
}

/// A job's connection to the server: the tab's SFTP session (requests are
/// multiplexed), or a dedicated FTP connection opened for this job.
enum Io {
    Sftp(Sftp),
    Ftp(FtpConn),
}

impl Io {
    async fn open(remote: &Remote) -> anyhow::Result<Self> {
        Ok(match remote {
            Remote::Sftp(s) => Io::Sftp(s.clone()),
            Remote::Ftp(c) => Io::Ftp(c.open().await?),
        })
    }

    /// `Some((is_dir, size))`, `None` if nothing is there.
    async fn stat(&mut self, path: &str) -> anyhow::Result<Option<(bool, u64)>> {
        match self {
            Io::Sftp(s) => Ok(s
                .metadata(path)
                .await
                .ok()
                .map(|m| (m.file_type().is_dir(), m.size.unwrap_or(0)))),
            Io::Ftp(c) => c.stat(path).await,
        }
    }

    async fn list(&mut self, dir: &str) -> anyhow::Result<Vec<Entry>> {
        match self {
            Io::Sftp(s) => super::sftp_list(s, dir).await,
            Io::Ftp(c) => c.list(dir).await,
        }
    }

    async fn mkdir(&mut self, path: &str) -> anyhow::Result<()> {
        match self {
            Io::Sftp(s) => super::sftp_mkdir(s, path).await,
            Io::Ftp(c) => c.mkdir(path).await,
        }
    }

    async fn remove_file(&mut self, path: &str) {
        match self {
            Io::Sftp(s) => {
                let _ = s.remove_file(path).await;
            }
            Io::Ftp(c) => {
                let _ = c.remove_file(path).await;
            }
        }
    }

    async fn close(self) {
        if let Io::Ftp(c) = self {
            c.quit().await;
        }
    }
}

/// Runs a job to completion (or error / cancel).
pub async fn run(remote: &Remote, job: &JobSpec) -> anyhow::Result<()> {
    let mut io = Io::open(remote).await?;
    let r = match job.direction {
        Direction::Upload => upload(&mut io, job).await,
        Direction::Download => download(&mut io, job).await,
    };
    io.close().await;
    r
}

fn local_rel(root: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .filter(|s| !s.is_empty())
        .fold(root.to_path_buf(), |p, s| p.join(s))
}

/// Walks a local folder (without following links into loops: links to
/// folders are skipped).
fn walk_local(root: &Path) -> anyhow::Result<Vec<Item>> {
    let mut items = Vec::new();
    let mut stack = vec![String::new()];
    while let Some(rel) = stack.pop() {
        let dir = local_rel(root, &rel);
        let rd =
            std::fs::read_dir(&dir).with_context(|| format!("cannot list {}", dir.display()))?;
        for e in rd {
            let e = e?;
            let name = e.file_name().to_string_lossy().into_owned();
            let child = if rel.is_empty() {
                name
            } else {
                format!("{rel}/{name}")
            };
            let ft = e.file_type()?;
            if ft.is_dir() {
                items.push(Item {
                    rel: child.clone(),
                    is_dir: true,
                    size: 0,
                });
                stack.push(child);
            } else if ft.is_file() || (ft.is_symlink() && e.path().is_file()) {
                let size = std::fs::metadata(e.path()).map(|m| m.len()).unwrap_or(0);
                items.push(Item {
                    rel: child,
                    is_dir: false,
                    size,
                });
            }
        }
    }
    // Parents before children.
    items.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok(items)
}

async fn walk_remote(io: &mut Io, root: &str, job: &JobSpec) -> anyhow::Result<Vec<Item>> {
    let mut items = Vec::new();
    let mut stack = vec![String::new()];
    while let Some(rel) = stack.pop() {
        job.check_cancel()?;
        let dir = if rel.is_empty() {
            root.to_string()
        } else {
            remote_join(root, &rel)
        };
        let entries: Vec<Entry> = io.list(&dir).await?;
        for e in entries {
            let child = if rel.is_empty() {
                e.name.clone()
            } else {
                format!("{rel}/{}", e.name)
            };
            if e.is_dir {
                // Links to folders are not followed (they may loop).
                if e.is_link {
                    continue;
                }
                items.push(Item {
                    rel: child.clone(),
                    is_dir: true,
                    size: 0,
                });
                stack.push(child);
            } else {
                items.push(Item {
                    rel: child,
                    is_dir: false,
                    size: e.size,
                });
            }
        }
    }
    items.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok(items)
}

async fn upload(io: &mut Io, job: &JobSpec) -> anyhow::Result<()> {
    let meta = tokio::fs::metadata(&job.local)
        .await
        .with_context(|| format!("cannot read {}", job.local.display()))?;
    if !meta.is_dir() {
        job.progress.total.store(meta.len(), Ordering::Relaxed);
        job.progress.files_total.store(1, Ordering::Relaxed);
        job.set_current(&job.local.file_name().unwrap_or_default().to_string_lossy());
        upload_file(io, job, &job.local, &job.remote).await?;
        job.progress.files_done.store(1, Ordering::Relaxed);
        return Ok(());
    }
    let root = job.local.clone();
    let items = tokio::task::spawn_blocking(move || walk_local(&root))
        .await
        .map_err(|e| anyhow!("{e}"))??;
    set_totals(job, &items);
    ensure_remote_dir(io, &job.remote).await?;
    for item in &items {
        job.check_cancel()?;
        let remote = remote_join(&job.remote, &item.rel);
        if item.is_dir {
            ensure_remote_dir(io, &remote).await?;
        } else {
            job.set_current(&item.rel);
            upload_file(io, job, &local_rel(&job.local, &item.rel), &remote).await?;
            job.progress.files_done.fetch_add(1, Ordering::Relaxed);
        }
    }
    Ok(())
}

async fn download(io: &mut Io, job: &JobSpec) -> anyhow::Result<()> {
    let (is_dir, size) = io
        .stat(&job.remote)
        .await?
        .ok_or_else(|| anyhow!("cannot read {}: no such file or folder", job.remote))?;
    if !is_dir {
        job.progress.total.store(size, Ordering::Relaxed);
        job.progress.files_total.store(1, Ordering::Relaxed);
        job.set_current(super::remote_name(&job.remote));
        download_file(io, job, &job.remote, &job.local).await?;
        job.progress.files_done.store(1, Ordering::Relaxed);
        return Ok(());
    }
    let items = walk_remote(io, &job.remote, job).await?;
    set_totals(job, &items);
    tokio::fs::create_dir_all(&job.local)
        .await
        .with_context(|| format!("cannot create {}", job.local.display()))?;
    for item in &items {
        job.check_cancel()?;
        let local = local_rel(&job.local, &item.rel);
        if item.is_dir {
            tokio::fs::create_dir_all(&local)
                .await
                .with_context(|| format!("cannot create {}", local.display()))?;
        } else {
            job.set_current(&item.rel);
            download_file(io, job, &remote_join(&job.remote, &item.rel), &local).await?;
            job.progress.files_done.fetch_add(1, Ordering::Relaxed);
        }
    }
    Ok(())
}

fn set_totals(job: &JobSpec, items: &[Item]) {
    let files = items.iter().filter(|i| !i.is_dir);
    job.progress
        .total
        .store(files.clone().map(|i| i.size).sum(), Ordering::Relaxed);
    job.progress
        .files_total
        .store(files.count() as u64, Ordering::Relaxed);
}

async fn ensure_remote_dir(io: &mut Io, path: &str) -> anyhow::Result<()> {
    match io.stat(path).await? {
        Some((true, _)) => Ok(()),
        Some((false, _)) => bail!("{path} exists and is not a folder"),
        None => io.mkdir(path).await,
    }
}

/// Copies `src` to `dst` in chunks, counting progress and honouring cancel.
async fn copy<R, W>(job: &JobSpec, src: &mut R, dst: &mut W, what: &str) -> anyhow::Result<()>
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
{
    let mut buf = vec![0u8; CHUNK];
    loop {
        job.check_cancel()?;
        let n = src
            .read(&mut buf)
            .await
            .with_context(|| format!("read failed ({what})"))?;
        if n == 0 {
            return Ok(());
        }
        dst.write_all(&buf[..n])
            .await
            .with_context(|| format!("write failed ({what})"))?;
        job.add_done(n as u64);
    }
}

async fn upload_file(io: &mut Io, job: &JobSpec, local: &Path, remote: &str) -> anyhow::Result<()> {
    let mut src = tokio::fs::File::open(local)
        .await
        .with_context(|| format!("cannot open {}", local.display()))?;
    let result = match io {
        Io::Sftp(sftp) => {
            let mut dst = sftp
                .create(remote)
                .await
                .map_err(|e| anyhow!("cannot create {remote}: {e}"))?;
            async {
                copy(job, &mut src, &mut dst, remote).await?;
                dst.shutdown()
                    .await
                    .with_context(|| format!("closing {remote} failed"))
            }
            .await
        }
        Io::Ftp(conn) => {
            let mut dst = conn.stor(remote).await?;
            match copy(job, &mut src, &mut dst, remote).await {
                Ok(()) => dst.finish().await.map_err(|e| {
                    anyhow!("upload of {remote} failed: {}", crate::ftp::describe(&e))
                }),
                Err(e) => {
                    drop(dst);
                    Err(e)
                }
            }
        }
    };
    if result.is_err() {
        // Do not leave a truncated copy behind.
        io.remove_file(remote).await;
    }
    result
}

async fn download_file(
    io: &mut Io,
    job: &JobSpec,
    remote: &str,
    local: &Path,
) -> anyhow::Result<()> {
    let mut dst = tokio::fs::File::create(local)
        .await
        .with_context(|| format!("cannot create {}", local.display()))?;
    let result = match io {
        Io::Sftp(sftp) => match sftp.open(remote).await {
            Ok(mut src) => copy(job, &mut src, &mut dst, remote).await,
            Err(e) => Err(anyhow!("cannot open {remote}: {e}")),
        },
        Io::Ftp(conn) => match conn.retr(remote).await {
            Ok(mut src) => match copy(job, &mut src, &mut dst, remote).await {
                Ok(()) => src.finish().await.map_err(|e| {
                    anyhow!("download of {remote} failed: {}", crate::ftp::describe(&e))
                }),
                Err(e) => {
                    drop(src);
                    Err(e)
                }
            },
            Err(e) => Err(e),
        },
    };
    let result = match result {
        Ok(()) => dst.flush().await.map_err(anyhow::Error::from),
        Err(e) => Err(e),
    };
    if result.is_err() {
        drop(dst);
        let _ = tokio::fs::remove_file(local).await;
    }
    result
}
