//! The transfer queue: uploads and downloads (files or whole folders) run on
//! the network runtime, at most `limit` at a time, with progress, cancel and
//! retry.
//!
//! The queue lives on the UI thread. A job does not keep a connection: it asks
//! for its tab's current SFTP session or FTP client when it starts (FTP jobs
//! then open a connection of their own). When the connection drops, a job
//! keeps what has arrived, waits, and goes on by itself (see `resume.rs`).

use super::resume::{local_part, upload_offset, CHECK};
pub use super::resume::{Interrupted, Resume, Source};
use super::{remote_join, Entry, Remote};
use crate::ftp::{FtpClient, FtpConn};
use crate::terminal::session::Sftp;
use anyhow::{anyhow, bail, Context as _};
use std::collections::VecDeque;
use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

/// Bytes per read/write. Large enough to keep SFTP pipelines busy, small
/// enough for responsive cancel and progress.
const CHUNK: usize = 256 * 1024;
/// Attempts without any progress before a waiting job gives up.
const MAX_ATTEMPTS: u32 = 6;
/// How long a server may take to show that it is still there.
const PROBE: Duration = Duration::from_secs(5);

/// The file access of a tab.
pub enum Access {
    Ready(Remote),
    /// Connecting: jobs wait for it.
    Soon,
    Gone,
}

impl From<Option<Remote>> for Access {
    fn from(r: Option<Remote>) -> Self {
        r.map_or(Access::Gone, Access::Ready)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Upload,
    Download,
}

#[derive(Debug, Clone, PartialEq)]
pub enum JobState {
    Queued,
    Running,
    /// The connection dropped; goes on when it is back.
    Waiting,
    Done,
    Failed(String),
    Cancelled,
}

impl JobState {
    pub fn is_active(&self) -> bool {
        matches!(
            self,
            JobState::Queued | JobState::Running | JobState::Waiting
        )
    }
}

/// Shared between the job task and the UI.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    /// Part of `done` that was there before this attempt.
    pub skipped: AtomicU64,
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
    resume: Arc<Mutex<Resume>>,
    /// The connection of the last attempt, attempts without progress, and
    /// when to try that same connection again.
    broken: usize,
    attempts: u32,
    next_try: Option<Instant>,
}

impl Job {
    fn report(&self, ok: bool, cancelled: bool) -> Finished {
        Finished {
            tab_id: self.tab_id,
            id: self.id,
            local: self.local.clone(),
            remote: self.remote.clone(),
            direction: self.direction,
            ok,
            cancelled,
            message: match &self.state {
                JobState::Failed(e) => format!("{} failed: {e}", self.name()),
                _ => self.name(),
            },
        }
    }

    /// Gives up what an interrupted attempt left: a partial local file is
    /// deleted, one on the server is returned for that.
    fn discard(&self) -> Option<Leftover> {
        let (rel, source) = self.resume.lock().ok()?.partial.take()?;
        match self.direction {
            Direction::Download => {
                remove_local_partial(&local_rel(&self.local, &rel), source);
                None
            }
            Direction::Upload => Some(Leftover {
                tab_id: self.tab_id,
                path: remote_rel(&self.remote, &rel),
                source,
            }),
        }
    }

    /// Would "Retry" go on where the job stopped?
    pub fn can_continue(&self) -> bool {
        matches!(self.state, JobState::Failed(_))
            && self
                .resume
                .lock()
                .is_ok_and(|r| r.partial.is_some() || !r.done.is_empty())
    }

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
        (secs > 0.2).then(|| {
            let done = self.progress.done.load(Ordering::Relaxed);
            let before = self.progress.skipped.load(Ordering::Relaxed);
            done.saturating_sub(before) as f64 / secs
        })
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

/// How an attempt ended.
type Outcome = Result<(), Failure>;

struct Failure {
    text: String,
    interrupted: bool,
}

struct Leftover {
    tab_id: u64,
    path: String,
    source: Source,
}

pub struct TransferQueue {
    pub jobs: VecDeque<Job>,
    next_id: u64,
    tx: Sender<(u64, Outcome)>,
    rx: Receiver<(u64, Outcome)>,
    /// Partial files on servers, to delete when the tab is connected.
    leftovers: Vec<Leftover>,
    /// Jobs that ended without running.
    ended: Vec<Finished>,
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
            leftovers: Vec::new(),
            ended: Vec::new(),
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
            resume: Arc::default(),
            broken: 0,
            attempts: 0,
            next_try: None,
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

    /// Tabs with jobs that need the connection now.
    pub fn waiting_tabs(&self) -> Vec<u64> {
        let mut tabs: Vec<u64> = self
            .jobs
            .iter()
            .filter(|j| matches!(j.state, JobState::Queued | JobState::Waiting))
            .map(|j| j.tab_id)
            .chain(self.leftovers.iter().map(|l| l.tab_id))
            .collect();
        tabs.sort_unstable();
        tabs.dedup();
        tabs
    }

    /// Starts queued and waiting jobs while fewer than `limit` run.
    /// `remote_for` gives a tab's current SFTP or FTP access.
    pub fn pump<A: Into<Access>>(
        &mut self,
        limit: usize,
        rt: &tokio::runtime::Handle,
        remote_for: impl Fn(u64) -> A,
    ) {
        let now = Instant::now();
        self.leftovers.retain(|l| {
            let Access::Ready(remote) = remote_for(l.tab_id).into() else {
                return true;
            };
            let (path, source) = (l.path.clone(), l.source);
            rt.spawn(async move {
                if let Ok(mut io) = Io::open(&remote).await {
                    io.remove_partial(&path, source).await;
                    io.close().await;
                }
            });
            false
        });
        let mut running = self.running();
        let mut wake: Option<Duration> = None;
        for job in self.jobs.iter_mut() {
            if running >= limit.max(1) {
                break;
            }
            let waiting = match job.state {
                JobState::Queued => false,
                JobState::Waiting => true,
                _ => continue,
            };
            let remote = match remote_for(job.tab_id).into() {
                Access::Ready(r) => r,
                Access::Soon => continue,
                Access::Gone => {
                    let why = if waiting {
                        "the connection was lost; Retry continues where it stopped"
                    } else {
                        "not connected"
                    };
                    job.state = JobState::Failed(why.into());
                    job.finished = Some(now);
                    if waiting {
                        self.ended.push(job.report(false, false));
                    }
                    continue;
                }
            };
            // The same connection may recover too, but not at once.
            if waiting && remote.id() == job.broken {
                if let Some(left) = job.next_try.and_then(|t| t.checked_duration_since(now)) {
                    if !left.is_zero() {
                        wake = Some(wake.map_or(left, |w| w.min(left)));
                        continue;
                    }
                }
            }
            job.broken = remote.id();
            job.state = JobState::Running;
            job.started = Some(now);
            job.finished = None;
            job.progress = Arc::default();
            running += 1;
            if job.direction == Direction::Upload {
                // It writes this file (again): nothing to clean up there.
                let (own, inside) = (&job.remote, format!("{}/", job.remote));
                self.leftovers
                    .retain(|l| l.path != *own && !l.path.starts_with(&inside));
            }
            let (id, tx, repaint) = (job.id, self.tx.clone(), self.repaint.clone());
            let spec = JobSpec {
                direction: job.direction,
                local: job.local.clone(),
                remote: job.remote.clone(),
                progress: job.progress.clone(),
                cancel: job.cancel.clone(),
                resume: job.resume.clone(),
                repaint: repaint.clone(),
            };
            rt.spawn(async move {
                let r = run(&remote, &spec).await.map_err(|e| Failure {
                    interrupted: e.is::<Interrupted>(),
                    text: format!("{e:#}"),
                });
                let _ = tx.send((id, r));
                if let Some(ctx) = repaint {
                    ctx.request_repaint();
                }
            });
        }
        if let (Some(ctx), Some(t)) = (&self.repaint, wake) {
            ctx.request_repaint_after(t);
        }
    }

    /// Collects finished jobs. Call every frame.
    pub fn poll(&mut self) -> Vec<Finished> {
        let mut out = std::mem::take(&mut self.ended);
        while let Ok((id, r)) = self.rx.try_recv() {
            let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) else {
                continue;
            };
            job.finished = Some(Instant::now());
            let cancelled = job.cancel.load(Ordering::Relaxed);
            let ok = r.is_ok();
            job.state = match r {
                Ok(()) => JobState::Done,
                Err(_) if cancelled => JobState::Cancelled,
                Err(e) if e.interrupted => {
                    let p = &job.progress;
                    if p.done.load(Ordering::Relaxed) > p.skipped.load(Ordering::Relaxed) {
                        job.attempts = 0;
                    }
                    job.attempts += 1;
                    if job.attempts <= MAX_ATTEMPTS {
                        let wait = (5 << (job.attempts - 1)).min(60);
                        job.next_try = Some(Instant::now() + Duration::from_secs(wait));
                        job.state = JobState::Waiting;
                        continue;
                    }
                    job.attempts = 0;
                    JobState::Failed(e.text)
                }
                Err(e) => JobState::Failed(e.text),
            };
            out.push(job.report(ok, cancelled));
        }
        out
    }

    pub fn cancel(&mut self, id: u64) {
        let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) else {
            return;
        };
        // A running job stops and cleans up by itself.
        job.cancel.store(true, Ordering::Relaxed);
        if matches!(job.state, JobState::Queued | JobState::Waiting) {
            job.state = JobState::Cancelled;
            job.finished = Some(Instant::now());
            self.leftovers.extend(job.discard());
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

    /// Puts a job back in the queue: a failed one goes on where it stopped, a
    /// cancelled one starts again.
    pub fn retry(&mut self, id: u64) {
        if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
            if matches!(job.state, JobState::Failed(_) | JobState::Cancelled) {
                if job.state == JobState::Cancelled {
                    job.resume = Arc::default();
                }
                job.attempts = 0;
                job.state = JobState::Queued;
                job.progress = Arc::default();
                job.cancel = Arc::default();
                job.started = None;
                job.finished = None;
            }
        }
    }

    pub fn remove(&mut self, id: u64) {
        self.clear(&[id]);
    }

    pub fn clear_finished(&mut self) {
        let ids: Vec<u64> = self.jobs.iter().map(|j| j.id).collect();
        self.clear(&ids);
    }

    /// Takes these jobs off the list, except active ones. What an
    /// interrupted one left behind is deleted.
    pub fn clear(&mut self, ids: &[u64]) {
        let leftovers = &mut self.leftovers;
        self.jobs.retain(|j| {
            let keep = j.state.is_active() || !ids.contains(&j.id);
            if !keep {
                leftovers.extend(j.discard());
            }
            keep
        });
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
        // Its connection is gone, so nothing can be deleted there any more.
        self.leftovers.retain(|l| l.tab_id != tab_id);
    }
}

// ----- job execution ------------------------------------------------------------

pub struct JobSpec {
    pub direction: Direction,
    pub local: PathBuf,
    pub remote: String,
    pub progress: Arc<Progress>,
    pub cancel: Arc<AtomicBool>,
    pub resume: Arc<Mutex<Resume>>,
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
            resume: Arc::default(),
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

impl JobSpec {
    /// This much was there already.
    fn add_skipped(&self, n: u64) {
        self.progress.skipped.fetch_add(n, Ordering::Relaxed);
        self.add_done(n);
    }

    fn with_resume<T>(&self, f: impl FnOnce(&mut Resume) -> T) -> T {
        f(&mut self.resume.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Can this file go on where it stopped?
    fn is_partial(&self, item: &Item) -> bool {
        self.with_resume(|r| {
            r.partial
                .as_ref()
                .is_some_and(|(rel, s)| *rel == item.rel && *s == item.source)
        })
    }

    /// The destination was created (or opened to go on).
    fn begin(&self, item: &Item) {
        self.with_resume(|r| r.partial = Some((item.rel.clone(), item.source)));
    }

    fn complete(&self, item: &Item) {
        self.with_resume(|r| {
            r.partial = None;
            r.done.insert(item.rel.clone(), item.source);
        });
        self.progress.files_done.fetch_add(1, Ordering::Relaxed);
    }

    /// Finished in an earlier attempt, and the source did not change.
    fn is_done(&self, item: &Item) -> bool {
        self.with_resume(|r| r.done.get(&item.rel) == Some(&item.source))
    }
}

/// Deletes a partial download, unless the file is no longer that.
fn remove_local_partial(path: &Path, source: Source) {
    let partial = std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() < source.size);
    if partial {
        let _ = std::fs::remove_file(path);
    }
}

fn remote_rel(root: &str, rel: &str) -> String {
    if rel.is_empty() {
        root.to_string()
    } else {
        remote_join(root, rel)
    }
}

/// One item of an expanded job: a folder to create or a file to copy.
struct Item {
    rel: String,
    is_dir: bool,
    source: Source,
}

impl Item {
    fn dir(rel: String) -> Self {
        let source = Source {
            size: 0,
            mtime: None,
        };
        Self {
            rel,
            is_dir: true,
            source,
        }
    }
}

pub(super) struct Stat {
    pub is_dir: bool,
    pub size: u64,
    pub mtime: Option<i64>,
}

/// A job's connection to the server: the tab's SFTP session (requests are
/// multiplexed), or a dedicated FTP connection opened for this job.
pub(super) enum Io {
    Sftp(Sftp),
    Ftp(FtpClient, Box<FtpConn>),
}

impl Io {
    pub(super) async fn open(remote: &Remote) -> anyhow::Result<Self> {
        Ok(match remote {
            Remote::Sftp(s) => Io::Sftp(s.clone()),
            Remote::Ftp(c) => Io::Ftp(c.clone(), Box::new(c.open().await?)),
        })
    }

    /// `None` if nothing is there.
    pub(super) async fn stat(&mut self, path: &str) -> anyhow::Result<Option<Stat>> {
        use russh_sftp::client::error::Error;
        match self {
            Io::Sftp(s) => match s.metadata(path).await {
                Ok(m) => Ok(Some(Stat {
                    is_dir: m.file_type().is_dir(),
                    size: m.size.unwrap_or(0),
                    mtime: m.mtime.map(i64::from),
                })),
                Err(Error::Status(_)) => Ok(None),
                Err(e) => Err(anyhow!("cannot look at {path}: {e}")),
            },
            Io::Ftp(_, c) => Ok(match c.stat(path).await? {
                Some((is_dir, size)) => Some(Stat {
                    is_dir,
                    size,
                    mtime: if is_dir { None } else { c.mtime(path).await },
                }),
                None => None,
            }),
        }
    }

    /// The last `len` bytes of a file, from `at` to its end; `None` if they
    /// cannot be read.
    pub(super) async fn read_end(
        &mut self,
        path: &str,
        at: u64,
        len: u64,
    ) -> anyhow::Result<Option<Vec<u8>>> {
        let mut buf = Vec::with_capacity(len as usize);
        let read = match self {
            Io::Sftp(s) => match s.open(path).await {
                Ok(mut f) => {
                    f.seek(SeekFrom::Start(at)).await?;
                    f.take(len).read_to_end(&mut buf).await.is_ok()
                }
                Err(_) => false,
            },
            Io::Ftp(_, c) => match c.retr_from(path, at).await {
                Ok(mut f) => {
                    let ok = (&mut f).take(len + 1).read_to_end(&mut buf).await.is_ok();
                    ok && buf.len() as u64 <= len && f.finish().await.is_ok()
                }
                Err(_) => false,
            },
        };
        if !read {
            self.reopen().await?;
        }
        Ok((read && buf.len() as u64 == len).then_some(buf))
    }

    /// A whole file, if it is not larger than `max`.
    pub(super) async fn read_file(&mut self, path: &str, max: u64) -> anyhow::Result<Vec<u8>> {
        let mut buf = Vec::new();
        let failed = || format!("cannot read {path}");
        match self {
            Io::Sftp(s) => {
                let f = s
                    .open(path)
                    .await
                    .map_err(|e| anyhow!("cannot open {path}: {e}"))?;
                f.take(max + 1)
                    .read_to_end(&mut buf)
                    .await
                    .with_context(failed)?;
            }
            Io::Ftp(_, c) => {
                let mut f = c.retr(path).await?;
                (&mut f)
                    .take(max + 1)
                    .read_to_end(&mut buf)
                    .await
                    .with_context(failed)?;
                if buf.len() as u64 <= max {
                    f.finish()
                        .await
                        .map_err(|e| anyhow!("cannot read {path}: {}", crate::ftp::describe(&e)))?;
                }
            }
        }
        if buf.len() as u64 > max {
            bail!("{path} is too large");
        }
        Ok(buf)
    }

    /// Replaces the contents of a file.
    pub(super) async fn write_file(&mut self, path: &str, data: &[u8]) -> anyhow::Result<()> {
        let failed = || format!("cannot write {path}");
        match self {
            Io::Sftp(s) => {
                let mut f = s
                    .create(path)
                    .await
                    .map_err(|e| anyhow!("cannot write {path}: {e}"))?;
                f.write_all(data).await.with_context(failed)?;
                f.shutdown().await.with_context(failed)
            }
            Io::Ftp(_, c) => {
                let mut f = c.stor(path).await?;
                f.write_all(data).await.with_context(failed)?;
                f.finish()
                    .await
                    .map_err(|e| anyhow!("cannot write {path}: {}", crate::ftp::describe(&e)))
            }
        }
    }

    /// A fresh FTP connection after a transfer was broken off half way.
    async fn reopen(&mut self) -> anyhow::Result<()> {
        if let Io::Ftp(client, conn) = self {
            **conn = client.open().await?;
        }
        Ok(())
    }

    /// Does the server still answer?
    async fn is_alive(&mut self) -> bool {
        use russh_sftp::client::error::Error;
        let probe = async {
            match self {
                Io::Sftp(s) => matches!(s.canonicalize(".").await, Ok(_) | Err(Error::Status(_))),
                Io::Ftp(_, c) => c.is_alive().await,
            }
        };
        tokio::time::timeout(PROBE, probe).await.unwrap_or(false)
    }

    /// Deletes a partial upload, unless the file is no longer that.
    async fn remove_partial(&mut self, path: &str, source: Source) {
        let work = async {
            if let Ok(Some(s)) = self.stat(path).await {
                if !s.is_dir && s.size < source.size {
                    self.remove_file(path).await;
                }
            }
        };
        let _ = tokio::time::timeout(PROBE * 2, work).await;
    }

    async fn list(&mut self, dir: &str) -> anyhow::Result<Vec<Entry>> {
        match self {
            Io::Sftp(s) => super::sftp_list(s, dir).await,
            Io::Ftp(_, c) => c.list(dir).await,
        }
    }

    async fn mkdir(&mut self, path: &str) -> anyhow::Result<()> {
        match self {
            Io::Sftp(s) => super::sftp_mkdir(s, path).await,
            Io::Ftp(_, c) => c.mkdir(path).await,
        }
    }

    async fn remove_file(&mut self, path: &str) {
        match self {
            Io::Sftp(s) => {
                let _ = s.remove_file(path).await;
            }
            Io::Ftp(_, c) => {
                let _ = c.remove_file(path).await;
            }
        }
    }

    pub(super) async fn close(self) {
        if let Io::Ftp(_, c) = self {
            c.quit().await;
        }
    }
}

/// Runs a job to completion (or error / cancel).
pub async fn run(remote: &Remote, job: &JobSpec) -> anyhow::Result<()> {
    let mut io = match Io::open(remote).await {
        Ok(io) => io,
        // An earlier attempt got through, so this is the network.
        Err(e) if job.with_resume(|r| r.partial.is_some() || !r.done.is_empty()) => {
            return Err(Interrupted(format!("{e:#}")).into());
        }
        Err(e) => return Err(e),
    };
    let r = match job.direction {
        Direction::Upload => upload(&mut io, job).await,
        Direction::Download => download(&mut io, job).await,
    };
    let r = match r {
        Err(e) if job.cancel.load(Ordering::Relaxed) || io.is_alive().await => {
            // Do not leave a truncated copy behind.
            if let Some((rel, source)) = job.with_resume(|r| r.partial.take()) {
                match job.direction {
                    Direction::Upload => {
                        io.remove_partial(&remote_rel(&job.remote, &rel), source)
                            .await
                    }
                    Direction::Download => {
                        remove_local_partial(&local_rel(&job.local, &rel), source)
                    }
                }
            }
            Err(e)
        }
        Err(e) => return Err(Interrupted(format!("{e:#}")).into()),
        Ok(()) => Ok(()),
    };
    io.close().await;
    r
}

fn local_rel(root: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .filter(|s| !s.is_empty())
        .fold(root.to_path_buf(), |p, s| p.join(s))
}

fn local_source(m: &std::fs::Metadata) -> Source {
    let mtime = m
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64);
    Source {
        size: m.len(),
        mtime,
    }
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
                items.push(Item::dir(child.clone()));
                stack.push(child);
            } else if ft.is_file() || (ft.is_symlink() && e.path().is_file()) {
                let source = std::fs::metadata(e.path()).map(|m| local_source(&m))?;
                items.push(Item {
                    rel: child,
                    is_dir: false,
                    source,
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
                items.push(Item::dir(child.clone()));
                stack.push(child);
            } else {
                items.push(Item {
                    rel: child,
                    is_dir: false,
                    source: Source {
                        size: e.size,
                        mtime: e.mtime,
                    },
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
        let item = Item {
            rel: String::new(),
            is_dir: false,
            source: local_source(&meta),
        };
        set_totals(job, std::slice::from_ref(&item));
        job.set_current(&job.local.file_name().unwrap_or_default().to_string_lossy());
        return upload_file(io, job, &item).await;
    }
    let root = job.local.clone();
    let items = tokio::task::spawn_blocking(move || walk_local(&root))
        .await
        .map_err(|e| anyhow!("{e}"))??;
    set_totals(job, &items);
    ensure_remote_dir(io, &job.remote).await?;
    for item in &items {
        job.check_cancel()?;
        if item.is_dir {
            ensure_remote_dir(io, &remote_join(&job.remote, &item.rel)).await?;
        } else {
            job.set_current(&item.rel);
            upload_file(io, job, item).await?;
        }
    }
    Ok(())
}

async fn download(io: &mut Io, job: &JobSpec) -> anyhow::Result<()> {
    let stat = io
        .stat(&job.remote)
        .await?
        .ok_or_else(|| anyhow!("cannot read {}: no such file or folder", job.remote))?;
    if !stat.is_dir {
        let item = Item {
            rel: String::new(),
            is_dir: false,
            source: Source {
                size: stat.size,
                mtime: stat.mtime,
            },
        };
        set_totals(job, std::slice::from_ref(&item));
        job.set_current(super::remote_name(&job.remote));
        return download_file(io, job, &item).await;
    }
    let items = walk_remote(io, &job.remote, job).await?;
    // Before anything is written: no name may lead out of the folder.
    for name in items.iter().flat_map(|i| i.rel.split('/')) {
        if super::local_name(name) != name {
            bail!(
                "“{name}” cannot be used as a file name on this computer; nothing was downloaded"
            );
        }
    }
    set_totals(job, &items);
    tokio::fs::create_dir_all(&job.local)
        .await
        .with_context(|| format!("cannot create {}", job.local.display()))?;
    for item in &items {
        job.check_cancel()?;
        if item.is_dir {
            let local = local_rel(&job.local, &item.rel);
            tokio::fs::create_dir_all(&local)
                .await
                .with_context(|| format!("cannot create {}", local.display()))?;
        } else {
            job.set_current(&item.rel);
            download_file(io, job, item).await?;
        }
    }
    Ok(())
}

fn set_totals(job: &JobSpec, items: &[Item]) {
    let files = items.iter().filter(|i| !i.is_dir);
    job.progress.total.store(
        files.clone().map(|i| i.source.size).sum(),
        Ordering::Relaxed,
    );
    job.progress
        .files_total
        .store(files.count() as u64, Ordering::Relaxed);
}

async fn ensure_remote_dir(io: &mut Io, path: &str) -> anyhow::Result<()> {
    match io.stat(path).await? {
        Some(s) if s.is_dir => Ok(()),
        Some(_) => bail!("{path} exists and is not a folder"),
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

async fn upload_file(io: &mut Io, job: &JobSpec, item: &Item) -> anyhow::Result<()> {
    let local = &local_rel(&job.local, &item.rel);
    let remote = &remote_rel(&job.remote, &item.rel);
    let size = item.source.size;
    if job.is_done(item) && matches!(io.stat(remote).await?, Some(s) if s.size == size) {
        job.add_skipped(size);
        job.progress.files_done.fetch_add(1, Ordering::Relaxed);
        return Ok(());
    }
    let mut offset = 0;
    if job.is_partial(item) {
        offset = upload_offset(io, local, remote, item.source).await?;
    }
    let resumed = offset > 0;
    let mut src = tokio::fs::File::open(local)
        .await
        .with_context(|| format!("cannot open {}", local.display()))?;
    match io {
        Io::Sftp(sftp) => {
            let mut dst = if resumed {
                // The part that was compared is written once more: with
                // several writes on their way, its end is the least certain.
                offset -= offset.min(CHECK);
                let mut f = sftp
                    .open_with_flags(remote.as_str(), russh_sftp::protocol::OpenFlags::WRITE)
                    .await
                    .map_err(|e| anyhow!("cannot continue {remote}: {e}"))?;
                f.seek(SeekFrom::Start(offset)).await?;
                f
            } else {
                sftp.create(remote.as_str())
                    .await
                    .map_err(|e| anyhow!("cannot create {remote}: {e}"))?
            };
            job.begin(item);
            src.seek(SeekFrom::Start(offset)).await?;
            job.add_skipped(offset);
            copy(job, &mut src, &mut dst, remote).await?;
            dst.shutdown()
                .await
                .with_context(|| format!("closing {remote} failed"))?;
        }
        Io::Ftp(_, conn) => {
            let mut dst = if resumed {
                conn.append(remote).await?
            } else {
                conn.stor(remote).await?
            };
            job.begin(item);
            src.seek(SeekFrom::Start(offset)).await?;
            job.add_skipped(offset);
            copy(job, &mut src, &mut dst, remote).await?;
            dst.finish()
                .await
                .map_err(|e| anyhow!("upload of {remote} failed: {}", crate::ftp::describe(&e)))?;
        }
    }
    if resumed {
        let there = io.stat(remote).await?.map(|s| s.size);
        if there != Some(size) {
            job.with_resume(|r| r.partial = None);
            bail!("{remote} did not come out right; Retry sends it again");
        }
    }
    job.complete(item);
    Ok(())
}

/// Opens the local part of a download to go on with it: the part from which
/// the server must send again, and those bytes for comparison.
async fn local_partial(local: &Path, source: Source) -> Option<(u64, Vec<u8>)> {
    let len = tokio::fs::metadata(local).await.ok()?.len();
    if len == 0 || len > source.size {
        return None;
    }
    let at = len - len.min(CHECK);
    Some((at, local_part(local, at, len - at).await?))
}

async fn download_file(io: &mut Io, job: &JobSpec, item: &Item) -> anyhow::Result<()> {
    let local = &local_rel(&job.local, &item.rel);
    let remote = &remote_rel(&job.remote, &item.rel);
    let size = item.source.size;
    if job.is_done(item)
        && tokio::fs::metadata(local)
            .await
            .is_ok_and(|m| m.len() == size)
    {
        job.add_skipped(size);
        job.progress.files_done.fetch_add(1, Ordering::Relaxed);
        return Ok(());
    }
    if job.is_partial(item) {
        if let Some((at, tail)) = local_partial(local, item.source).await {
            if continue_download(io, job, item, at, &tail).await? {
                job.complete(item);
                return Ok(());
            }
            io.reopen().await?;
        }
    }
    let create = || async {
        let f = tokio::fs::File::create(local)
            .await
            .with_context(|| format!("cannot create {}", local.display()));
        if f.is_ok() {
            job.begin(item);
        }
        f
    };
    match io {
        Io::Sftp(sftp) => {
            let mut src = sftp
                .open(remote.as_str())
                .await
                .map_err(|e| anyhow!("cannot open {remote}: {e}"))?;
            receive(job, &mut src, &mut create().await?, remote).await?;
        }
        Io::Ftp(_, conn) => {
            let mut src = conn.retr(remote).await?;
            receive(job, &mut src, &mut create().await?, remote).await?;
            src.finish().await.map_err(|e| {
                anyhow!("download of {remote} failed: {}", crate::ftp::describe(&e))
            })?;
        }
    }
    job.complete(item);
    Ok(())
}

/// Goes on with a partial download from `at`, where the server must have the
/// bytes `tail` (the end of what is here). `false` if it does not.
async fn continue_download(
    io: &mut Io,
    job: &JobSpec,
    item: &Item,
    at: u64,
    tail: &[u8],
) -> anyhow::Result<bool> {
    let local = &local_rel(&job.local, &item.rel);
    let remote = &remote_rel(&job.remote, &item.rel);
    let offset = at + tail.len() as u64;
    let mut same = vec![0; tail.len()];
    let open = || async {
        let mut dst = tokio::fs::OpenOptions::new()
            .write(true)
            .open(local)
            .await
            .with_context(|| format!("cannot open {}", local.display()))?;
        dst.seek(SeekFrom::Start(offset)).await?;
        job.add_skipped(offset);
        anyhow::Ok(dst)
    };
    match io {
        Io::Sftp(sftp) => {
            let Ok(mut src) = sftp.open(remote.as_str()).await else {
                return Ok(false);
            };
            src.seek(SeekFrom::Start(at)).await?;
            if src.read_exact(&mut same).await.is_err() || same != tail {
                return Ok(false);
            }
            receive(job, &mut src, &mut open().await?, remote).await?;
        }
        Io::Ftp(_, conn) => {
            // Servers without REST start from the beginning.
            let Ok(mut src) = conn.retr_from(remote, at).await else {
                return Ok(false);
            };
            if src.read_exact(&mut same).await.is_err() || same != tail {
                return Ok(false);
            }
            receive(job, &mut src, &mut open().await?, remote).await?;
            src.finish().await.map_err(|e| {
                anyhow!("download of {remote} failed: {}", crate::ftp::describe(&e))
            })?;
        }
    }
    let len = tokio::fs::metadata(local).await?.len();
    if len != item.source.size {
        job.with_resume(|r| r.partial = None);
        bail!(
            "{} did not come out right; Retry fetches it again",
            local.display()
        );
    }
    Ok(true)
}

/// [`copy`] into a local file. What has arrived is on disk afterwards, also
/// when the transfer broke off.
async fn receive<R: tokio::io::AsyncRead + Unpin>(
    job: &JobSpec,
    src: &mut R,
    dst: &mut tokio::fs::File,
    remote: &str,
) -> anyhow::Result<()> {
    let r = copy(job, src, dst, remote).await;
    let flushed = dst.flush().await;
    r?;
    Ok(flushed?)
}
