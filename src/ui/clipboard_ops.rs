//! Copy and paste of the application: turns the shortcuts into clipboard
//! requests, delivers the answers, and asks before a risky paste. The
//! clipboard itself is only touched by its worker ([`crate::utils::clipboard`]).

use super::keys::Combo;
use super::terminal_view::{self, TerminalRequest};
use super::{style, widgets};
use crate::app::RustermXApp;
use crate::core::event::Level;
use crate::terminal::paste::{self, Concerns};
use crate::utils::clipboard::{Answer, Target};
use alacritty_terminal::term::TermMode;
use eframe::egui::{self, Event, Key, Modifiers, RichText};
use std::time::Instant;

/// A paste waiting for the user's decision.
pub struct PastePrompt {
    pub tab: u64,
    pub text: String,
    pub concerns: Concerns,
    dont_ask: bool,
    focused: bool,
}

/// Which shortcut list is being extended (Settings › Keyboard).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyList {
    Copy,
    Paste,
}

/// Recording a new shortcut.
#[derive(Default)]
pub struct KeyCapture {
    pub list: Option<KeyList>,
    pub error: Option<String>,
}

enum Clip {
    Copy,
    Cut,
    Paste,
}

fn clip_key(key: Key, m: Modifiers) -> Option<Clip> {
    let only_shift = m.shift && !m.command && !m.alt;
    let only_cmd = m.command && !m.alt;
    match key {
        Key::Copy => Some(Clip::Copy),
        Key::Cut => Some(Clip::Cut),
        Key::Paste => Some(Clip::Paste),
        Key::C if only_cmd => Some(Clip::Copy),
        Key::X if only_cmd => Some(Clip::Cut),
        Key::V if only_cmd => Some(Clip::Paste),
        Key::Insert if only_cmd && !m.shift => Some(Clip::Copy),
        Key::Insert if only_shift => Some(Clip::Paste),
        Key::Delete if only_shift => Some(Clip::Cut),
        _ => None,
    }
}

impl RustermXApp {
    /// The windowing layer reads the clipboard on the UI thread for these
    /// shortcuts, which freezes the window while another application is slow
    /// to answer. That is switched off (`clipboard_shortcuts: false`), so
    /// the keys arrive here. A focused terminal handles its own.
    pub fn clipboard_keys(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if self.view.key_capture.list.is_some() {
            self.capture_key(raw);
            return;
        }
        if self.view.terminal_focused {
            return;
        }
        let mut paste = false;
        raw.events.retain_mut(|e| {
            let Event::Key {
                key,
                pressed,
                modifiers,
                ..
            } = e
            else {
                return true;
            };
            let Some(c) = clip_key(*key, *modifiers) else {
                return true;
            };
            if !*pressed {
                return false;
            }
            match c {
                Clip::Copy => *e = Event::Copy,
                Clip::Cut => *e = Event::Cut,
                Clip::Paste => {
                    paste = true;
                    return false;
                }
            }
            true
        });
        if paste {
            if let Some(id) = ctx.memory(|m| m.focused()) {
                self.read_clipboard(Target::Widget(id));
            }
        }
    }

    fn capture_key(&mut self, raw: &mut egui::RawInput) {
        let mut pressed = None;
        raw.events.retain(|e| match e {
            Event::Key {
                key,
                pressed: down,
                modifiers,
                ..
            } => {
                if *down {
                    pressed = Some(Combo::new(*key, *modifiers));
                }
                false
            }
            Event::Text(_) => false,
            _ => true,
        });
        let Some(c) = pressed else { return };
        let capture = &mut self.view.key_capture;
        if c.key == Key::Escape {
            *capture = KeyCapture::default();
            return;
        }
        let t = &mut self.settings.terminal;
        let label = c.label();
        let taken = t.copy_keys.iter().chain(&t.paste_keys).any(|k| *k == label);
        if let Some(e) = c.problem() {
            capture.error = Some(e);
        } else if taken {
            capture.error = Some(format!("{label} is already in use for copy or paste."));
        } else {
            match capture.list {
                Some(KeyList::Copy) => t.copy_keys.push(label),
                _ => t.paste_keys.push(label),
            }
            *capture = KeyCapture::default();
            self.mark_settings_dirty();
        }
    }

    pub fn read_clipboard(&mut self, target: Target) {
        if let Err(e) = self.clipboard.read(target) {
            self.notify(Level::Warning, e);
        }
    }

    pub(crate) fn poll_clipboard(&mut self) {
        for a in self.clipboard.poll() {
            match a {
                Answer::Text(Target::Terminal(tab), text) => {
                    if !self.view.lock.locked {
                        self.request_paste(tab, &text);
                    }
                }
                Answer::Text(Target::Widget(id), text) => {
                    let ctx = self.egui_ctx.clone();
                    if ctx.memory(|m| m.focused()) == Some(id) {
                        ctx.input_mut(|i| i.events.push(Event::Paste(text)));
                    }
                }
                Answer::Empty(Target::Terminal(_)) => {
                    self.notify(Level::Info, "There is no text on the clipboard.")
                }
                Answer::Empty(_) => {}
                Answer::Failed(e) => self.notify(Level::Warning, e),
            }
        }
    }

    /// Takes over what widgets copied this frame, so the window layer does
    /// not write the clipboard on the UI thread.
    pub(crate) fn collect_copies(&mut self, ctx: &egui::Context) {
        let mut copied = Vec::new();
        ctx.output_mut(|o| {
            o.commands.retain_mut(|c| match c {
                egui::OutputCommand::CopyText(t) => {
                    copied.push(std::mem::take(t));
                    false
                }
                _ => true,
            });
        });
        for t in copied {
            self.clipboard.write(t);
        }
    }

    /// Carries out what the terminal of `tab` asked for this frame.
    pub(crate) fn terminal_request(&mut self, tab: u64, r: TerminalRequest) {
        match r {
            TerminalRequest::Copy(text) => self.copy_from_terminal(tab, text, None),
            TerminalRequest::Paste => self.read_clipboard(Target::Terminal(tab)),
            TerminalRequest::PasteText(t) => self.request_paste(tab, &t),
            TerminalRequest::OpenUrl(url) => self.open_link(&url),
        }
    }

    pub(crate) fn copy_from_terminal(&mut self, tab: u64, text: String, html: Option<String>) {
        if text.is_empty() {
            return;
        }
        match html {
            Some(h) => self.clipboard.write_html(text, h),
            None => self.clipboard.write(text),
        }
        self.view.copied_flash = Some((tab, Instant::now()));
    }

    /// Opens a web address from terminal output in the browser.
    pub(crate) fn open_link(&mut self, url: &str) {
        if !crate::terminal::links::is_safe_url(url) {
            self.notify(Level::Warning, "Only http and https addresses are opened.");
            return;
        }
        let url = url.to_string();
        self.in_background(
            move || crate::utils::reveal::open_url(&url).map_err(|e| e.to_string()),
            |app, r| {
                if let Some(Err(e)) = r {
                    app.notify(Level::Error, format!("Could not open the link: {e}"));
                }
            },
        );
    }

    /// Pastes `text` into a terminal, asking first when the settings say so.
    pub fn request_paste(&mut self, tab: u64, text: &str) {
        let Some(sess) = self.terminals.get(&tab) else {
            return;
        };
        if sess.state != crate::terminal::session::ConnState::Connected {
            return;
        }
        let bracketed = sess.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
        let p = &self.settings.terminal.paste;
        let text = paste::normalize(text, p.trim_trailing_newline);
        let large = p.confirm_large.then_some(p.large_kb as usize * 1024);
        let concerns = Concerns::of(&text, bracketed, p.confirm_multiline, large);
        if concerns.any() {
            self.view.paste_prompt = Some(PastePrompt {
                tab,
                text,
                concerns,
                dont_ask: false,
                focused: false,
            });
        } else {
            let _ = self.paste_now(tab, &text);
        }
    }

    /// Pastes without asking; `false` if it could not be sent.
    pub(crate) fn paste_now(&mut self, tab: u64, text: &str) -> bool {
        let Some(sess) = self.terminals.get_mut(&tab) else {
            return false;
        };
        let bracketed = {
            let mut t = sess.term.lock();
            t.scroll_display(alacritty_terminal::grid::Scroll::Bottom);
            t.selection = None;
            t.mode().contains(TermMode::BRACKETED_PASTE)
        };
        let sent = sess.paste(text, bracketed);
        if !sent {
            self.notify(
                Level::Info,
                "The previous paste is still being sent (Esc cancels it).",
            );
        }
        sent
    }
}

/// "Paste 12 lines?"
pub fn paste_dialog(ctx: &egui::Context, app: &mut RustermXApp) {
    let chrome = app.chrome;
    let Some(p) = app.view.paste_prompt.as_mut() else {
        return;
    };
    if !app.terminals.contains_key(&p.tab) {
        app.view.paste_prompt = None;
        return;
    }
    enum Pick {
        Paste,
        SingleLine,
        Cancel,
    }
    let mut pick = None;
    let lines = p.text.lines().count();
    let modal = egui::Modal::new(egui::Id::unique("paste_dialog"))
        .frame(widgets::dialog_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width(460.0);
            let title = if lines > 1 {
                format!("Paste {lines} lines?")
            } else {
                "Paste this text?".to_string()
            };
            ui.label(RichText::new(title).font(style::font_title(ui)));
            let size = crate::utils::process_stats::format_bytes(p.text.len() as u64);
            let why = match (p.concerns.multiline, p.concerns.large) {
                (true, _) => format!(
                    "The program in this terminal runs each line as soon as it arrives ({size})."
                ),
                _ => {
                    format!("This is a large paste ({size}). Esc stops it while it is being sent.")
                }
            };
            ui.label(RichText::new(why).color(chrome.text_secondary));
            ui.add_space(8.0);
            egui::Frame::NONE
                .fill(chrome.bg_input)
                .corner_radius(super::tokens::radius::CONTROL)
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for l in p.text.lines().take(PREVIEW_LINES) {
                        ui.add(
                            egui::Label::new(RichText::new(preview_line(l)).monospace()).truncate(),
                        );
                    }
                    if lines > PREVIEW_LINES {
                        let more = lines - PREVIEW_LINES;
                        ui.label(
                            RichText::new(format!("… and {more} more line(s)"))
                                .small()
                                .color(chrome.text_muted),
                        );
                    }
                });
            ui.add_space(8.0);
            ui.checkbox(&mut p.dont_ask, "Don't ask again")
                .on_hover_text("Can be turned on again in Settings › Keyboard");
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let r = widgets::primary_button(ui, &chrome, "Paste");
                if !p.focused {
                    p.focused = true;
                    r.request_focus();
                }
                if r.clicked() {
                    pick = Some(Pick::Paste);
                }
                if lines > 1 && widgets::secondary_button(ui, "Paste as single line").clicked() {
                    pick = Some(Pick::SingleLine);
                }
                if widgets::secondary_button(ui, "Cancel").clicked() {
                    pick = Some(Pick::Cancel);
                }
            });
        });
    if modal.should_close() {
        pick = Some(Pick::Cancel);
    }
    let Some(pick) = pick else { return };
    let Some(p) = app.view.paste_prompt.take() else {
        return;
    };
    if let Some(t) = app.terminals.get_mut(&p.tab) {
        t.focus_requested = true;
    }
    if matches!(pick, Pick::Cancel) {
        return;
    }
    if p.dont_ask {
        let s = &mut app.settings.terminal.paste;
        s.confirm_multiline &= !p.concerns.multiline;
        s.confirm_large &= !p.concerns.large;
        app.mark_settings_dirty();
    }
    let _ = match pick {
        Pick::SingleLine => app.paste_now(p.tab, &paste::single_line(&p.text)),
        _ => app.paste_now(p.tab, &p.text),
    };
}

const PREVIEW_LINES: usize = 8;

/// One line of the preview, with control characters made visible.
fn preview_line(l: &str) -> String {
    let mut s: String = l
        .chars()
        .take(200)
        .map(|c| match c {
            '\t' => ' ',
            c if c.is_control() => '·',
            c => c,
        })
        .collect();
    if s.is_empty() {
        s.push(' ');
    }
    s
}

/// "Copied" and paste progress over a terminal's top-right corner.
pub fn overlays(ui: &egui::Ui, app: &mut RustermXApp, tab: u64, rect: egui::Rect) {
    const SHOW: f32 = 0.9;
    let text = if let Some(done) = app.terminals.get(&tab).and_then(|t| t.pasting()) {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(100));
        Some(format!("Pasting… {:.0} % · Esc to cancel", done * 100.0))
    } else {
        match app.view.copied_flash {
            Some((id, at)) if id == tab => {
                let age = at.elapsed().as_secs_f32();
                if age < SHOW {
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_secs_f32(SHOW - age));
                    Some("Copied".to_string())
                } else {
                    app.view.copied_flash = None;
                    None
                }
            }
            _ => None,
        }
    };
    super::motion::flash(ui.ctx(), &app.chrome, ("terminal_note", tab), text, rect);
}

pub use terminal_view::{selection_html, selection_text};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_usual_shortcuts_reach_text_fields() {
        let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
        assert!(matches!(clip_key(Key::V, ctrl), Some(Clip::Paste)));
        assert!(matches!(clip_key(Key::C, ctrl), Some(Clip::Copy)));
        assert!(matches!(clip_key(Key::Insert, ctrl), Some(Clip::Copy)));
        assert!(matches!(
            clip_key(Key::Insert, Modifiers::SHIFT),
            Some(Clip::Paste)
        ));
        assert!(clip_key(Key::V, Modifiers::NONE).is_none());
        assert!(clip_key(Key::Insert, Modifiers::NONE).is_none());
        // AltGr+V types a character on some layouts.
        assert!(clip_key(Key::V, ctrl | Modifiers::ALT).is_none());
    }

    #[test]
    fn previews_show_hidden_characters() {
        assert_eq!(preview_line("a\x1b[1m\tb"), "a·[1m b");
    }
}
