//! One-off work on its own thread, with the result picked up by a later
//! frame: key derivation, file dialogs, exports.

use eframe::egui;
use std::sync::mpsc::{channel, Receiver, TryRecvError};

pub struct Task<T>(Receiver<T>);

/// The state of a [`Task`].
pub enum Poll<T> {
    Running,
    Done(T),
    /// The work panicked or could not be started.
    Lost,
}

impl<T: Send + 'static> Task<T> {
    pub fn spawn(ctx: &egui::Context, work: impl FnOnce() -> T + Send + 'static) -> Self {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("rustermx-task".into())
            .spawn(move || {
                let _ = tx.send(work());
                ctx.request_repaint();
            });
        if let Err(e) = spawned {
            tracing::warn!("could not start a background task: {e}");
        }
        Self(rx)
    }

    pub fn poll(&self) -> Poll<T> {
        match self.0.try_recv() {
            Ok(v) => Poll::Done(v),
            Err(TryRecvError::Empty) => Poll::Running,
            Err(TryRecvError::Disconnected) => Poll::Lost,
        }
    }
}
