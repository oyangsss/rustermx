//! The terminal model: an `alacritty_terminal::Term` shared between the UI
//! thread (rendering, selection, scrolling) and the I/O side (SSH task or
//! PTY thread, which feed it bytes).
//!
//! Requests the terminal makes *back* to the host (device-attribute replies,
//! colour queries, size reports) are written straight to the connection by
//! [`Listener`], without a round trip through the UI thread.

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi::Rgb;
use std::borrow::Cow;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

/// Writes bytes to the remote side (SSH channel or PTY).
pub type Writer = Arc<dyn Fn(Cow<'static, [u8]>) + Send + Sync>;

/// Events the terminal reports to the UI.
#[derive(Debug, Clone, PartialEq)]
pub enum TermEvent {
    Title(Option<String>),
    Bell,
    /// OSC 52 clipboard write requested by the remote program.
    ClipboardStore(String),
    /// Local shell process exited.
    ChildExit(Option<i32>),
}

/// Size of the terminal grid in cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridSize {
    pub cols: u16,
    pub rows: u16,
    pub cell_w: u16,
    pub cell_h: u16,
}

impl GridSize {
    pub const DEFAULT: GridSize = GridSize {
        cols: 80,
        rows: 24,
        cell_w: 8,
        cell_h: 16,
    };

    pub fn window_size(self) -> WindowSize {
        WindowSize {
            num_lines: self.rows,
            num_cols: self.cols,
            cell_width: self.cell_w,
            cell_height: self.cell_h,
        }
    }
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.rows as usize
    }
    fn screen_lines(&self) -> usize {
        self.rows as usize
    }
    fn columns(&self) -> usize {
        self.cols as usize
    }
}

struct ListenerInner {
    events: Mutex<Sender<TermEvent>>,
    repaint: Option<eframe::egui::Context>,
    writer: Mutex<Option<Writer>>,
    /// Foreground and background answered to OSC 10/11 colour queries (vim
    /// uses these to pick a light or dark scheme).
    colors: Mutex<(Rgb, Rgb)>,
    size: Mutex<GridSize>,
}

/// The `EventListener` given to `Term`. Cheap to clone.
#[derive(Clone)]
pub struct Listener(Arc<ListenerInner>);

impl Listener {
    pub fn new(events: Sender<TermEvent>, repaint: Option<eframe::egui::Context>) -> Self {
        Self(Arc::new(ListenerInner {
            events: Mutex::new(events),
            repaint,
            writer: Mutex::new(None),
            colors: Mutex::new((
                Rgb {
                    r: 255,
                    g: 255,
                    b: 255,
                },
                Rgb { r: 0, g: 0, b: 0 },
            )),
            size: Mutex::new(GridSize::DEFAULT),
        }))
    }

    /// Connects the listener to the remote side (replaced on reconnect).
    pub fn set_writer(&self, w: Option<Writer>) {
        if let Ok(mut slot) = self.0.writer.lock() {
            *slot = w;
        }
    }

    pub fn set_colors(&self, fg: Rgb, bg: Rgb) {
        if let Ok(mut c) = self.0.colors.lock() {
            *c = (fg, bg);
        }
    }

    pub fn set_size(&self, size: GridSize) {
        if let Ok(mut s) = self.0.size.lock() {
            *s = size;
        }
    }

    pub fn repaint(&self) {
        if let Some(ctx) = &self.0.repaint {
            ctx.request_repaint();
        }
    }

    fn write(&self, s: String) {
        let w = self.0.writer.lock().ok().and_then(|w| w.clone());
        if let Some(w) = w {
            w(Cow::Owned(s.into_bytes()));
        }
    }

    fn emit(&self, ev: TermEvent) {
        if let Ok(tx) = self.0.events.lock() {
            let _ = tx.send(ev);
        }
        self.repaint();
    }
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        match event {
            Event::PtyWrite(s) => self.write(s),
            Event::ColorRequest(index, fmt) => {
                let (fg, bg) = self.0.colors.lock().map(|c| *c).unwrap_or_default();
                // 256 = foreground, 257 = background (NamedColor numbering).
                let color = match index {
                    256 => Some(fg),
                    257 => Some(bg),
                    _ => None,
                };
                if let Some(c) = color {
                    self.write(fmt(c));
                }
            }
            Event::TextAreaSizeRequest(fmt) => {
                let size = self.0.size.lock().map(|s| *s).unwrap_or(GridSize::DEFAULT);
                self.write(fmt(size.window_size()));
            }
            Event::Title(t) => self.emit(TermEvent::Title(Some(t))),
            Event::ResetTitle => self.emit(TermEvent::Title(None)),
            Event::Bell => self.emit(TermEvent::Bell),
            Event::ClipboardStore(_, text) => self.emit(TermEvent::ClipboardStore(text)),
            Event::ChildExit(status) => self.emit(TermEvent::ChildExit(status.code())),
            // Reading the local clipboard from the remote side (OSC 52 query)
            // is refused: it would let any server read what the user copied.
            Event::ClipboardLoad(..) => {}
            Event::Wakeup | Event::MouseCursorDirty | Event::CursorBlinkingChange => self.repaint(),
            Event::Exit => {}
        }
    }
}

pub type SharedTerm = Arc<FairMutex<Term<Listener>>>;

/// Creates a terminal with `scrollback` lines of history.
pub fn new_term(listener: Listener, size: GridSize, scrollback: usize) -> SharedTerm {
    let config = Config {
        scrolling_history: scrollback,
        ..Config::default()
    };
    listener.set_size(size);
    Arc::new(FairMutex::new(Term::new(config, &size, listener)))
}

/// Byte-stream parser. One per terminal, owned by whoever feeds it.
pub struct Feeder {
    parser: alacritty_terminal::vte::ansi::Processor,
}

impl Default for Feeder {
    fn default() -> Self {
        Self {
            parser: alacritty_terminal::vte::ansi::Processor::new(),
        }
    }
}

impl Feeder {
    pub fn feed(&mut self, term: &SharedTerm, bytes: &[u8]) {
        let mut t = term.lock();
        self.parser.advance(&mut *t, bytes);
    }

    /// Synchronized-update mode (`CSI ? 2026 h`) holds output back until the
    /// program ends the update. Returns `true` while output is held, so the
    /// caller can call [`Self::flush_sync`] after a short delay.
    pub fn sync_pending(&self) -> bool {
        self.parser.sync_timeout().sync_timeout().is_some()
    }

    /// Ends a synchronized update that the program never closed.
    pub fn flush_sync(&mut self, term: &SharedTerm) {
        let mut t = term.lock();
        self.parser.stop_sync(&mut *t);
    }
}

/// Plain text of the visible screen (used by tests and "copy all").
pub fn screen_text(term: &SharedTerm) -> String {
    use alacritty_terminal::index::{Column, Line, Point};
    let t = term.lock();
    let rows = t.screen_lines();
    let cols = t.columns();
    let mut out = String::new();
    for r in 0..rows {
        let start = Point::new(Line(r as i32), Column(0));
        let end = Point::new(Line(r as i32), Column(cols.saturating_sub(1)));
        let line = t.bounds_to_string(start, end);
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

/// Undoes what a program that lost its connection left switched on: full
/// screen, mouse reports, bracketed paste, colours, a hidden cursor.
pub const RESET_MODES: &[u8] = b"\x1b[?1049l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1005l\
\x1b[?1006l\x1b[?2004l\x1b[?1l\x1b>\x1b[?25h\x1b[?7h\x1b7\x1b[r\x1b8\x1b(B\x0f\x1b[0m";

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn feed_and_read_back() {
        let (tx, rx) = channel();
        let listener = Listener::new(tx, None);
        let written = Arc::new(Mutex::new(Vec::<u8>::new()));
        let w = written.clone();
        listener.set_writer(Some(Arc::new(move |b| {
            w.lock().unwrap().extend_from_slice(&b)
        })));
        let term = new_term(listener, GridSize::DEFAULT, 100);
        let mut f = Feeder::default();
        f.feed(
            &term,
            b"hello \x1b[31mred\x1b[0m\r\nline2\x1b]0;my title\x07",
        );
        let text = screen_text(&term);
        assert!(text.starts_with("hello red\nline2\n"));
        assert_eq!(rx.try_recv(), Ok(TermEvent::Title(Some("my title".into()))));
        // Primary device attributes query is answered through the writer.
        f.feed(&term, b"\x1b[c");
        assert!(!written.lock().unwrap().is_empty());
    }
}
