//! Continuing an interrupted transfer where it stopped.
//!
//! A job remembers which files are complete and which one was cut off. Before
//! going on, the source must be unchanged and the end of what is already
//! there must be the same bytes as in the source; otherwise that file starts
//! from the beginning.

use super::transfer::Io;
use std::collections::HashMap;
use std::io::SeekFrom;
use std::path::Path;
use tokio::io::{AsyncReadExt, AsyncSeekExt};

/// How much of the end of a partial file is compared with the source.
pub(super) const CHECK: u64 = 64 * 1024;

/// How a source file is recognised as unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Source {
    pub size: u64,
    pub mtime: Option<i64>,
}

/// What a job has got done; survives its attempts.
#[derive(Debug, Default)]
pub struct Resume {
    /// Complete files, relative to the job root (empty: the root itself).
    pub(super) done: HashMap<String, Source>,
    /// The file that was cut off.
    pub(super) partial: Option<(String, Source)>,
}

/// The transfer stopped because the connection did, not because the server
/// or the disk refused something. What has arrived was kept.
#[derive(Debug)]
pub struct Interrupted(pub String);

impl std::fmt::Display for Interrupted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Interrupted {}

/// `len` bytes of a local file from `at`; `None` if they are not there.
pub(super) async fn local_part(path: &Path, at: u64, len: u64) -> Option<Vec<u8>> {
    let mut f = tokio::fs::File::open(path).await.ok()?;
    f.seek(SeekFrom::Start(at)).await.ok()?;
    let mut buf = vec![0; len as usize];
    f.read_exact(&mut buf).await.ok()?;
    Some(buf)
}

/// Where an upload can go on: the length of the remote part if its end
/// matches the local file, otherwise 0.
pub(super) async fn upload_offset(
    io: &mut Io,
    local: &Path,
    remote: &str,
    source: Source,
) -> anyhow::Result<u64> {
    let there = match io.stat(remote).await? {
        Some(s) if !s.is_dir && s.size > 0 && s.size <= source.size => s.size,
        _ => return Ok(0),
    };
    let tail = there.min(CHECK);
    let Some(ours) = local_part(local, there - tail, tail).await else {
        return Ok(0);
    };
    let theirs = io.read_end(remote, there - tail, tail).await?;
    Ok(if theirs.as_deref() == Some(&ours[..]) {
        there
    } else {
        0
    })
}
