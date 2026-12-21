//! Bounded event bus from background work to the UI thread.
//!
//! The UI is single-threaded (egui immediate mode). Network tasks added in
//! later phases (SSH sessions, SFTP transfers) run on a Tokio runtime and
//! report back through an [`EventSender`]. Sending wakes the UI with
//! `request_repaint`, so an idle application does no work at all.
//!
//! The channel is bounded: a misbehaving producer cannot grow memory without
//! limit. High-volume byte streams (terminal output) get their own dedicated
//! bounded channels per session instead of going through this bus.

use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};

/// Capacity of the shared notification channel.
pub const EVENT_CAPACITY: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Success,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AppEvent {
    /// A user-facing notification (shown as a toast).
    Notify { level: Level, message: String },
}

/// Cloneable handle given to background tasks.
#[derive(Clone)]
pub struct EventSender {
    tx: SyncSender<AppEvent>,
    repaint: Option<eframe::egui::Context>,
}

impl EventSender {
    /// Sends without blocking. Returns `false` if the queue is full or the
    /// UI has shut down; notifications are best-effort by design.
    pub fn send(&self, event: AppEvent) -> bool {
        let ok = match self.tx.try_send(event) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                tracing::warn!("event queue full; dropping notification");
                false
            }
            Err(TrySendError::Disconnected(_)) => false,
        };
        if ok {
            if let Some(ctx) = &self.repaint {
                ctx.request_repaint();
            }
        }
        ok
    }

    pub fn notify(&self, level: Level, message: impl Into<String>) -> bool {
        self.send(AppEvent::Notify {
            level,
            message: message.into(),
        })
    }
}

pub struct EventBus {
    tx: SyncSender<AppEvent>,
    rx: Receiver<AppEvent>,
    repaint: Option<eframe::egui::Context>,
}

impl EventBus {
    pub fn new(repaint: Option<eframe::egui::Context>) -> Self {
        let (tx, rx) = sync_channel(EVENT_CAPACITY);
        Self { tx, rx, repaint }
    }

    pub fn sender(&self) -> EventSender {
        EventSender {
            tx: self.tx.clone(),
            repaint: self.repaint.clone(),
        }
    }

    /// Drains up to `max` pending events (bounded work per frame).
    pub fn drain(&self, max: usize) -> Vec<AppEvent> {
        self.rx.try_iter().take(max).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_and_drainable() {
        let bus = EventBus::new(None);
        let tx = bus.sender();
        for i in 0..EVENT_CAPACITY {
            assert!(tx.notify(Level::Info, format!("{i}")));
        }
        assert!(!tx.notify(Level::Info, "overflow"), "queue must be bounded");
        assert_eq!(bus.drain(10).len(), 10);
        assert_eq!(bus.drain(usize::MAX).len(), EVENT_CAPACITY - 10);
    }
}
