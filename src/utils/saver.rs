//! Writes configuration files on a background thread. Every write is
//! flushed to disk before it replaces the old file, which can take long on a
//! slow or busy disk (or with a virus scanner) and must not hold up a frame.

use super::fs::write_atomic;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread::JoinHandle;

pub struct Saver {
    tx: Option<Sender<(PathBuf, String)>>,
    errors: Receiver<String>,
    worker: Option<JoinHandle<()>>,
}

impl Default for Saver {
    fn default() -> Self {
        let (tx, rx) = channel::<(PathBuf, String)>();
        let (err_tx, errors) = channel();
        let worker = std::thread::Builder::new()
            .name("rustermx-save".into())
            .spawn(move || {
                while let Ok(first) = rx.recv() {
                    // Only the newest version of each file matters.
                    let mut jobs = vec![first];
                    for (path, text) in rx.try_iter() {
                        match jobs.iter_mut().find(|j| j.0 == path) {
                            Some(j) => j.1 = text,
                            None => jobs.push((path, text)),
                        }
                    }
                    for (path, text) in jobs {
                        if let Err(e) = write_atomic(&path, text.as_bytes()) {
                            let _ = err_tx.send(format!("{e:#}"));
                        }
                    }
                }
            })
            .ok();
        Self {
            tx: Some(tx),
            errors,
            worker,
        }
    }
}

impl Saver {
    /// Queues `text` to replace the file at `path`.
    pub fn save(&self, path: PathBuf, text: String) {
        let job = (path, text);
        let failed = match &self.tx {
            Some(tx) if self.worker.is_some() => tx.send(job).err().map(|e| e.0),
            _ => Some(job),
        };
        // No worker (or it is gone): write here rather than lose the change.
        if let Some((path, text)) = failed {
            if let Err(e) = write_atomic(&path, text.as_bytes()) {
                tracing::warn!("could not save: {e:#}");
            }
        }
    }

    /// Errors since the last call.
    pub fn errors(&self) -> Vec<String> {
        self.errors.try_iter().collect()
    }

    /// Waits until everything queued is on disk (when quitting).
    pub fn finish(&mut self) {
        self.tx = None;
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

impl Drop for Saver {
    fn drop(&mut self) {
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_version_is_on_disk_after_finish() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.toml");
        let mut s = Saver::default();
        for i in 0..50 {
            s.save(path.clone(), format!("v{i}"));
        }
        s.finish();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "v49");
        // Still usable (written directly) after `finish`.
        s.save(path.clone(), "last".into());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "last");
    }

    #[test]
    fn errors_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file");
        std::fs::write(&file, "x").unwrap();
        let mut s = Saver::default();
        s.save(file.join("below-a-file"), "x".into());
        s.finish();
        assert_eq!(s.errors().len(), 1);
    }
}
