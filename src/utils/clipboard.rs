//! The system clipboard, used from a worker thread only.
//!
//! Reading the clipboard waits for the application that owns it: Windows
//! asks the owner to render the data, X11 and Wayland ask it to send the
//! data. A busy or frozen owner therefore stalls the reader, and on the UI
//! thread that is a frozen window ("Not Responding"). Here the UI only posts
//! requests and picks up answers in a later frame. A read that takes longer
//! than [`TIMEOUT`] is given up and its late answer is thrown away.

use eframe::egui;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

pub const TIMEOUT: Duration = Duration::from_secs(2);

/// Where clipboard text that was asked for goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// The terminal of this tab.
    Terminal(u64),
    /// The text field that had keyboard focus.
    Widget(egui::Id),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Answer {
    Text(Target, String),
    /// The clipboard holds no text.
    Empty(Target),
    /// Something could not be done (message for the user).
    Failed(String),
}

/// What the worker does with the clipboard. A trait so tests can use a slow
/// or in-memory one.
pub trait Backend {
    /// `Ok(None)`: there is no text on the clipboard.
    fn get(&mut self) -> Result<Option<String>, String>;
    fn set(&mut self, text: &str, html: Option<&str>) -> Result<(), String>;
}

enum Job {
    Read(u64),
    Write { text: String, html: Option<String> },
}

enum Done {
    Read(u64, Result<Option<String>, String>),
    WriteFailed(String),
}

pub struct Clipboard {
    tx: Option<Sender<Job>>,
    rx: Receiver<Done>,
    /// Closes when the worker has ended (its clipboard is dropped).
    ended: Receiver<()>,
    ctx: egui::Context,
    seq: u64,
    /// The read being waited for.
    pending: Option<(u64, Target, Instant)>,
    /// A read the worker has not come back from (possibly given up).
    outstanding: Option<u64>,
}

impl Clipboard {
    /// `make` runs on the worker thread.
    pub fn with_backend<B: Backend + 'static>(
        ctx: egui::Context,
        make: impl FnOnce() -> B + Send + 'static,
    ) -> Self {
        let (tx, jobs) = channel::<Job>();
        let (done, rx) = channel();
        let (ended_tx, ended) = channel::<()>();
        let repaint = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("rustermx-clipboard".into())
            .spawn(move || {
                let _ended = ended_tx;
                let mut backend = make();
                for job in jobs {
                    let answer = match job {
                        Job::Read(seq) => Done::Read(seq, backend.get()),
                        Job::Write { text, html } => match backend.set(&text, html.as_deref()) {
                            Ok(()) => continue,
                            Err(e) => Done::WriteFailed(e),
                        },
                    };
                    if done.send(answer).is_err() {
                        return;
                    }
                    repaint.request_repaint();
                }
            });
        if let Err(e) = spawned {
            tracing::warn!("no clipboard thread: {e}");
        }
        Self {
            tx: Some(tx),
            rx,
            ended,
            ctx,
            seq: 0,
            pending: None,
            outstanding: None,
        }
    }

    /// A clipboard private to this process (tests, headless runs).
    pub fn in_memory(ctx: egui::Context) -> Self {
        Self::with_backend(ctx, Memory::default)
    }

    /// The system clipboard. `wayland` is the window's `wl_display` when it
    /// runs natively on Wayland.
    pub fn system(ctx: egui::Context, display: Display) -> Self {
        #[cfg(target_os = "linux")]
        if let Some(d) = display.0 {
            // SAFETY: the display outlives the clipboard: `Drop` waits for
            // the worker, and the app is dropped before the event loop.
            let wl = unsafe { smithay_clipboard::Clipboard::new(d.as_ptr()) };
            return Self::with_backend(ctx, move || Wayland(wl));
        }
        let _ = display;
        Self::with_backend(ctx, || System(None))
    }

    fn send(&self, job: Job) -> bool {
        self.tx.as_ref().is_some_and(|tx| tx.send(job).is_ok())
    }

    /// Asks for the clipboard text; it arrives through [`Self::poll`].
    pub fn read(&mut self, target: Target) -> Result<(), &'static str> {
        const BUSY: &str = "The clipboard is still waiting for another application.";
        if let Some((_, waiting, _)) = &self.pending {
            // The same key pressed again (or held) while waiting.
            return if *waiting == target {
                Ok(())
            } else {
                Err(BUSY)
            };
        }
        if self.outstanding.is_some() {
            return Err(BUSY);
        }
        self.seq += 1;
        if !self.send(Job::Read(self.seq)) {
            return Err("The clipboard is not available.");
        }
        self.pending = Some((self.seq, target, Instant::now()));
        self.outstanding = Some(self.seq);
        self.ctx.request_repaint_after(TIMEOUT);
        Ok(())
    }

    pub fn write(&self, text: String) {
        self.send(Job::Write { text, html: None });
    }

    /// Formatted text, with `text` for programs that take plain text only.
    pub fn write_html(&self, text: String, html: String) {
        self.send(Job::Write {
            text,
            html: Some(html),
        });
    }

    /// Forgets the read being waited for (the window was locked).
    pub fn cancel(&mut self) {
        self.pending = None;
    }

    pub fn poll(&mut self) -> Vec<Answer> {
        let mut out = Vec::new();
        while let Ok(done) = self.rx.try_recv() {
            match done {
                Done::Read(seq, result) => {
                    if self.outstanding == Some(seq) {
                        self.outstanding = None;
                    }
                    // Given up, or cancelled: too late.
                    let Some((_, target, _)) = self.pending.take_if(|p| p.0 == seq) else {
                        continue;
                    };
                    out.push(match result {
                        Ok(Some(t)) if !t.is_empty() => Answer::Text(target, t),
                        Ok(_) => Answer::Empty(target),
                        Err(e) => Answer::Failed(format!("Could not read the clipboard: {e}")),
                    });
                }
                Done::WriteFailed(e) => {
                    out.push(Answer::Failed(format!("Could not copy: {e}")));
                }
            }
        }
        if self.pending.take_if(|p| p.2.elapsed() >= TIMEOUT).is_some() {
            out.push(Answer::Failed(
                "Nothing pasted: the application that owns the clipboard does not answer.".into(),
            ));
        } else if let Some((_, _, since)) = &self.pending {
            self.ctx
                .request_repaint_after(TIMEOUT.saturating_sub(since.elapsed()));
        }
        out
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        // Let queued copies finish, but never hang on a stuck clipboard.
        self.tx = None;
        let _ = self.ended.recv_timeout(Duration::from_secs(1));
    }
}

/// The window's Wayland display, if it has one.
#[derive(Default)]
pub struct Display(#[cfg(target_os = "linux")] Option<std::ptr::NonNull<std::ffi::c_void>>);

impl Display {
    pub fn of(_cc: &eframe::CreationContext<'_>) -> Self {
        #[cfg(target_os = "linux")]
        {
            use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
            Self(match _cc.display_handle().map(|h| h.as_raw()) {
                Ok(RawDisplayHandle::Wayland(h)) => Some(h.display),
                _ => None,
            })
        }
        #[cfg(not(target_os = "linux"))]
        Self()
    }
}

#[derive(Default)]
struct Memory(Option<String>);

impl Backend for Memory {
    fn get(&mut self) -> Result<Option<String>, String> {
        Ok(self.0.clone())
    }
    fn set(&mut self, text: &str, _html: Option<&str>) -> Result<(), String> {
        self.0 = Some(text.to_string());
        Ok(())
    }
}

/// Windows, macOS and X11. Opened on first use and kept open: on X11 the
/// copied text is served from here.
struct System(Option<arboard::Clipboard>);

impl System {
    /// Runs `f`, trying again for a moment while another program has the
    /// clipboard open.
    fn run<T>(
        &mut self,
        f: impl Fn(&mut arboard::Clipboard) -> Result<T, arboard::Error>,
    ) -> Result<T, arboard::Error> {
        let end = Instant::now() + Duration::from_millis(800);
        loop {
            if self.0.is_none() {
                self.0 = Some(arboard::Clipboard::new()?);
            }
            let Some(c) = self.0.as_mut() else {
                return Err(arboard::Error::ClipboardNotSupported);
            };
            match f(c) {
                Err(arboard::Error::ClipboardOccupied) if Instant::now() < end => {
                    std::thread::sleep(Duration::from_millis(40));
                }
                r => return r,
            }
        }
    }
}

impl Backend for System {
    fn get(&mut self) -> Result<Option<String>, String> {
        match self.run(|c| c.get_text()) {
            Ok(t) => Ok(Some(t)),
            Err(arboard::Error::ContentNotAvailable) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
    fn set(&mut self, text: &str, html: Option<&str>) -> Result<(), String> {
        self.run(|c| match html {
            Some(h) => c.set_html(h, Some(text)),
            None => c.set_text(text),
        })
        .map_err(|e| e.to_string())
    }
}

#[cfg(target_os = "linux")]
struct Wayland(smithay_clipboard::Clipboard);

#[cfg(target_os = "linux")]
impl Backend for Wayland {
    fn get(&mut self) -> Result<Option<String>, String> {
        // An empty clipboard is reported as an error too.
        Ok(self.0.load().ok())
    }
    fn set(&mut self, text: &str, _html: Option<&str>) -> Result<(), String> {
        self.0.store(text);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Slow(Duration);
    impl Backend for Slow {
        fn get(&mut self) -> Result<Option<String>, String> {
            std::thread::sleep(self.0);
            Ok(Some("late".into()))
        }
        fn set(&mut self, _: &str, _: Option<&str>) -> Result<(), String> {
            Ok(())
        }
    }

    fn wait(c: &mut Clipboard, max: Duration) -> Vec<Answer> {
        let end = Instant::now() + max;
        loop {
            let a = c.poll();
            if !a.is_empty() || Instant::now() > end {
                return a;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn copies_and_pastes() {
        let mut c = Clipboard::in_memory(Default::default());
        c.read(Target::Terminal(7)).unwrap();
        assert_eq!(wait(&mut c, TIMEOUT), [Answer::Empty(Target::Terminal(7))]);
        c.write("hello".into());
        c.read(Target::Terminal(7)).unwrap();
        assert_eq!(
            wait(&mut c, TIMEOUT),
            [Answer::Text(Target::Terminal(7), "hello".into())]
        );
    }

    #[test]
    fn a_stuck_owner_never_blocks_the_caller() {
        let mut c =
            Clipboard::with_backend(Default::default(), || Slow(Duration::from_millis(2600)));
        let t = Instant::now();
        c.read(Target::Terminal(1)).unwrap();
        assert!(c.poll().is_empty());
        assert!(t.elapsed() < Duration::from_millis(100));
        // Given up after the timeout, with a message…
        assert!(matches!(wait(&mut c, TIMEOUT * 2)[..], [Answer::Failed(_)]));
        assert!(t.elapsed() < Duration::from_millis(2500));
        // …while the worker is stuck a new read is refused…
        assert!(c.read(Target::Terminal(1)).is_err());
        // …and the late answer is not pasted.
        assert!(wait(&mut c, Duration::from_millis(900)).is_empty());
        assert!(c.read(Target::Terminal(1)).is_ok());
    }

    #[test]
    fn a_cancelled_read_is_not_delivered() {
        let mut c = Clipboard::with_backend(Default::default(), || Slow(Duration::from_millis(50)));
        c.read(Target::Terminal(1)).unwrap();
        c.cancel();
        assert!(wait(&mut c, Duration::from_millis(200)).is_empty());
    }
}
