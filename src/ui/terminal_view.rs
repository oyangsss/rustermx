//! The interactive terminal widget: paints the alacritty grid with the
//! active theme and turns keyboard, mouse, wheel and clipboard input into
//! terminal input.
//!
//! Rendering cost is proportional to the visible cells only. Runs of
//! same-styled ASCII text are laid out as one galley (cached by egui while
//! unchanged); other characters are placed cell by cell so wide and
//! fallback-font glyphs never shift the grid.

use crate::core::settings::{CursorStyle, FontWeight, RightClick, TerminalSettings};
use crate::terminal::emulator::GridSize;
use crate::terminal::input::{self, MouseAction, MouseButton as TermButton};
use crate::terminal::links::{self, Hit};
use crate::terminal::session::{ConnState, TerminalSession};
use crate::themes::palette::{Rgb, TerminalTheme};
use crate::ui::{fonts, keys, term_glyphs};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::{Color as AnsiColor, CursorShape};
use eframe::egui::{
    self, Align2, CornerRadius, Event, EventFilter, FontId, Key, Modifiers, PointerButton, Pos2,
    Rect, Sense, Stroke, StrokeKind, Vec2,
};

/// Inner padding between the widget edge and the grid.
const PAD: f32 = super::tokens::size::TERMINAL_PADDING;
/// Most lines sent per wheel event in alternate-scroll mode.
const MAX_WHEEL_LINES: i32 = 20;

#[derive(Clone, Default)]
struct ViewMemory {
    wheel_acc: f32,
    zoom_acc: f32,
    mouse_down: Option<TermButton>,
    last_cell: Option<(usize, usize)>,
}

/// What the user asked for in the terminal; the application carries it out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalRequest {
    Copy(String),
    /// Paste the clipboard.
    Paste,
    /// Paste this text (the primary selection on Linux).
    PasteText(String),
    OpenUrl(String),
}

pub struct TerminalOutput {
    pub focused: bool,
    pub requests: Vec<TerminalRequest>,
    pub response: egui::Response,
    /// The context menu was asked for, with what is under the pointer.
    pub open_menu: Option<Option<Hit>>,
    /// Ctrl+wheel notches this frame (positive = zoom in).
    pub zoom_steps: i32,
}

struct Palette<'a> {
    theme: &'a TerminalTheme,
    colors: &'a Colors,
}

impl Palette<'_> {
    fn named(&self, idx: usize) -> Rgb {
        if let Some(c) = self.colors[idx] {
            return Rgb(c.r, c.g, c.b);
        }
        let t = self.theme;
        match idx {
            0..=15 => t.ansi[idx],
            256 | 267 => t.foreground,
            257 => t.background,
            258 => t.cursor_color(),
            259..=266 => t.ansi[idx - 259].mix(t.background, 0.35),
            268 => t.foreground.mix(t.background, 0.35),
            _ => t.foreground,
        }
    }

    fn indexed(&self, i: u8) -> Rgb {
        let i = i as usize;
        if let Some(c) = self.colors[i] {
            return Rgb(c.r, c.g, c.b);
        }
        match i {
            0..=15 => self.theme.ansi[i],
            16..=231 => {
                let n = i - 16;
                let level = |v: usize| if v == 0 { 0 } else { (55 + v * 40) as u8 };
                Rgb(level(n / 36), level((n / 6) % 6), level(n % 6))
            }
            _ => {
                let v = (8 + (i - 232) * 10) as u8;
                Rgb(v, v, v)
            }
        }
    }

    fn resolve(&self, c: AnsiColor) -> Rgb {
        match c {
            AnsiColor::Spec(rgb) => Rgb(rgb.r, rgb.g, rgb.b),
            AnsiColor::Named(n) => self.named(n as usize),
            AnsiColor::Indexed(i) => self.indexed(i),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Style {
    fg: Rgb,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
}

/// One cell, resolved for painting.
struct PaintCell {
    col: usize,
    c: char,
    zerowidth: Option<String>,
    wide: bool,
    bg: Rgb,
    style: Style,
}

pub fn has_selection(sess: &TerminalSession) -> bool {
    let t = sess.term.lock();
    t.selection.as_ref().is_some_and(|s| !s.is_empty())
}

/// The selected text. Lines the terminal wrapped are joined, spaces at line
/// ends are dropped, and a triple-clicked line comes without its line end
/// (so pasting it does not run it).
pub fn selection_text(sess: &TerminalSession) -> String {
    let t = sess.term.lock();
    let whole_lines = t
        .selection
        .as_ref()
        .is_some_and(|s| s.ty == SelectionType::Lines);
    clean_copy(&t.selection_to_string().unwrap_or_default(), whole_lines)
}

fn clean_copy(text: &str, whole_lines: bool) -> String {
    let text = if whole_lines {
        text.strip_suffix('\n').unwrap_or(text)
    } else {
        text
    };
    text.split('\n')
        .map(|l| l.trim_end_matches(' '))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The selection as HTML with the colours of `theme`.
pub fn selection_html(sess: &TerminalSession, theme: &TerminalTheme, font: &str) -> String {
    let t = sess.term.lock();
    let content = t.renderable_content();
    let pal = Palette {
        theme,
        colors: content.colors,
    };
    let font: String = super::fonts::font_label(font)
        .chars()
        .filter(|c| c.is_alphanumeric() || " -_".contains(*c))
        .collect();
    let mut html = format!(
        "<pre style=\"font-family:'{font}',monospace;color:{};background-color:{};\">",
        hex(theme.foreground),
        hex(theme.background)
    );
    let Some(range) = t.selection.as_ref().and_then(|s| s.to_range(&t)) else {
        return String::new();
    };
    let grid = t.grid();
    let last = t.last_column();
    for l in range.start.line.0..=range.end.line.0 {
        let row = &grid[Line(l)];
        let cols: Vec<usize> = (0..t.columns())
            .filter(|&c| range.contains(Point::new(Line(l), Column(c))))
            .collect();
        let wrapped = !range.is_block && row[last].flags.contains(Flags::WRAPLINE);
        // Trailing blanks without a background of their own are not text.
        let blank = |c: usize| {
            let cell = &row[Column(c)];
            cell.c == ' ' && cell_colors(&pal, cell).1 == theme.background
        };
        let end = if wrapped {
            cols.len()
        } else {
            cols.iter().rposition(|&c| !blank(c)).map_or(0, |n| n + 1)
        };
        let mut open: Option<String> = None;
        for &c in &cols[..end] {
            let cell = &row[Column(c)];
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            let (fg, bg) = cell_colors(&pal, cell);
            let mut css = String::new();
            if fg != theme.foreground {
                css += &format!("color:{};", hex(fg));
            }
            if bg != theme.background {
                css += &format!("background-color:{};", hex(bg));
            }
            for (flag, rule) in [
                (Flags::BOLD, "font-weight:bold;"),
                (Flags::ITALIC, "font-style:italic;"),
                (Flags::ALL_UNDERLINES, "text-decoration:underline;"),
                (Flags::STRIKEOUT, "text-decoration:line-through;"),
            ] {
                if cell.flags.intersects(flag) {
                    css += rule;
                }
            }
            if open.as_deref() != Some(css.as_str()) {
                if open.is_some_and(|o| !o.is_empty()) {
                    html += "</span>";
                }
                if !css.is_empty() {
                    html += &format!("<span style=\"{css}\">");
                }
                open = Some(css);
            }
            for ch in std::iter::once(cell.c).chain(cell.zerowidth().into_iter().flatten().copied())
            {
                match ch {
                    '<' => html += "&lt;",
                    '>' => html += "&gt;",
                    '&' => html += "&amp;",
                    c if c.is_control() => html.push(' '),
                    c => html.push(c),
                }
            }
        }
        if open.is_some_and(|o| !o.is_empty()) {
            html += "</span>";
        }
        if !wrapped && l != range.end.line.0 {
            html.push('\n');
        }
    }
    html += "</pre>";
    html
}

fn hex(c: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", c.0, c.1, c.2)
}

/// Selects the scrollback and the screen.
pub fn select_all(sess: &TerminalSession) {
    let mut t = sess.term.lock();
    let start = Point::new(t.topmost_line(), Column(0));
    let end = Point::new(t.bottommost_line(), t.last_column());
    let mut sel = Selection::new(SelectionType::Simple, start, Side::Left);
    sel.update(end, Side::Right);
    t.selection = Some(sel);
}

/// Text and background colour of a cell, with its attributes applied.
fn cell_colors(pal: &Palette, cell: &alacritty_terminal::term::cell::Cell) -> (Rgb, Rgb) {
    let flags = cell.flags;
    let mut fg = pal.resolve(cell.fg);
    let mut bg = pal.resolve(cell.bg);
    if flags.contains(Flags::BOLD) {
        if let AnsiColor::Named(n) = cell.fg {
            if (n as usize) < 8 {
                fg = pal.named(n as usize + 8);
            }
        }
    }
    if flags.contains(Flags::DIM) {
        fg = fg.mix(bg, 0.4);
    }
    if flags.contains(Flags::INVERSE) {
        std::mem::swap(&mut fg, &mut bg);
    }
    if flags.contains(Flags::HIDDEN) {
        fg = bg;
    }
    (fg, bg)
}

/// Shows the terminal filling the available space.
pub fn show(
    ui: &mut egui::Ui,
    sess: &mut TerminalSession,
    theme: &TerminalTheme,
    ts: &TerminalSettings,
    id_salt: u64,
) -> TerminalOutput {
    let ctx = ui.ctx().clone();
    let faces = super::fonts::terminal_faces(&ctx, &ts.font_family, ts.font_size);
    let tf = TextFaces {
        regular: if ts.font_weight == FontWeight::Bold {
            faces.bold.clone()
        } else {
            faces.regular.clone()
        },
        bold: faces.bold.clone(),
        real_bold: faces.has_bold,
        spacing: ts.letter_spacing,
    };
    let font = tf.regular.clone();
    let (glyph_w, row_h) = ctx.fonts_mut(|f| (f.glyph_width(&font, 'M'), f.row_height(&font)));
    let cell_w = (glyph_w + tf.spacing).max(1.0);
    let ligatures = ts.ligatures;
    let cell_h = (row_h * ts.line_height.clamp(0.8, 2.5)).round().max(1.0);

    let rect = ui.available_rect_before_wrap();
    ui.allocate_rect(rect, Sense::hover());
    let id = ui.make_persistent_id(("terminal", id_salt));
    let resp = ui.interact(rect, id, Sense::click_and_drag());
    let mut inner = rect.shrink(PAD);
    // Optional gutter: "[HH:MM:SS] " and/or a 6-digit line number.
    let gutter_chars =
        if ts.gutter_timestamps { 11 } else { 0 } + if ts.gutter_line_numbers { 7 } else { 0 };
    let gutter_left = inner.left();
    if gutter_chars > 0 {
        inner.min.x += gutter_chars as f32 * cell_w + 4.0;
    }

    let cols = ((inner.width() / cell_w).floor() as u16).max(2);
    let rows = ((inner.height() / cell_h).floor() as u16).max(1);
    sess.request_size(GridSize {
        cols,
        rows,
        cell_w: cell_w.round() as u16,
        cell_h: cell_h as u16,
    });
    // The size in use, which follows the widget with a short delay.
    let (cols, rows) = (sess.size.cols, sess.size.rows);
    sess.listener
        .set_colors(to_ansi_rgb(theme.foreground), to_ansi_rgb(theme.background));

    // A pending focus request waits while a modal (e.g. the password prompt)
    // disables the UI, so the terminal gets the keyboard once it closes.
    let take_focus = ui.is_enabled() && std::mem::take(&mut sess.focus_requested);
    if take_focus || resp.clicked() || resp.drag_started() {
        resp.request_focus();
    }
    let focused = resp.has_focus();
    if focused {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                id,
                EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            )
        });
    }
    if resp.hovered() {
        ctx.set_cursor_icon(egui::CursorIcon::Text);
    }

    let mut mem: ViewMemory = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    let connected = sess.state == ConnState::Connected;
    let mode = *sess.term.lock().mode();
    let mut out: Vec<u8> = Vec::new();
    let mut typed = false;
    let mut requests = Vec::new();

    // ----- keyboard & clipboard ---------------------------------------------
    let events = if focused {
        ui.input(|i| i.events.clone())
    } else {
        Vec::new()
    };
    // Alt+key sends ESC+key; the platform may also report the key as text in
    // the same frame, which must not be sent twice.
    let mut skip_text: Option<char> = None;
    // The same for Option as Meta on macOS, whose text is another character.
    let mut skip_any = false;
    for ev in &events {
        match ev {
            Event::Text(t) | Event::Ime(egui::ImeEvent::Commit(t)) => {
                if std::mem::take(&mut skip_any) {
                    continue;
                }
                let mut t = t.as_str();
                if let Some(c) = skip_text.take() {
                    if let Some(rest) = t.strip_prefix(c) {
                        t = rest;
                    }
                }
                if !t.is_empty() {
                    out.extend_from_slice(t.as_bytes());
                    typed = true;
                }
            }
            Event::Key {
                key,
                pressed: true,
                modifiers: m,
                ..
            } => {
                skip_text = None;
                skip_any = false;
                let ctrl_only = m.ctrl && !m.shift && !m.alt;
                if sess.pasting().is_some()
                    && (*key == Key::Escape || (ctrl_only && *key == Key::C))
                {
                    sess.cancel_paste();
                    continue;
                }
                if keys::matches(&ts.copy_keys, *key, *m) || *key == Key::Copy {
                    if has_selection(sess) {
                        requests.push(TerminalRequest::Copy(selection_text(sess)));
                    }
                    continue;
                }
                if keys::matches(&ts.paste_keys, *key, *m)
                    || *key == Key::Paste
                    || (ts.ctrl_v_pastes && ctrl_only && *key == Key::V)
                {
                    requests.push(TerminalRequest::Paste);
                    continue;
                }
                if ts.ctrl_c_copies && ctrl_only && *key == Key::C && has_selection(sess) {
                    requests.push(TerminalRequest::Copy(selection_text(sess)));
                    sess.term.lock().selection = None;
                    continue;
                }
                if m.mac_cmd {
                    // Cmd belongs to RustermX, never to the program.
                    match key {
                        Key::C if has_selection(sess) => {
                            requests.push(TerminalRequest::Copy(selection_text(sess)));
                        }
                        Key::V => requests.push(TerminalRequest::Paste),
                        _ => {}
                    }
                    continue;
                }
                if m.shift && !m.ctrl && !m.alt && !mode.contains(TermMode::ALT_SCREEN) {
                    let scroll = match key {
                        Key::PageUp => Some(Scroll::PageUp),
                        Key::PageDown => Some(Scroll::PageDown),
                        Key::Home => Some(Scroll::Top),
                        Key::End => Some(Scroll::Bottom),
                        _ => None,
                    };
                    if let Some(s) = scroll {
                        sess.term.lock().scroll_display(s);
                        continue;
                    }
                }
                // AltGr arrives as Ctrl+Alt on Windows: leave printable keys
                // to the text event that carries the actual character.
                if cfg!(windows) && m.ctrl && m.alt && is_printable_key(*key) {
                    continue;
                }
                // Option types characters on a Mac (@ or | on many keyboards).
                if cfg!(target_os = "macos") && m.alt && !m.ctrl && is_printable_key(*key) {
                    if !ts.option_is_meta {
                        continue;
                    }
                    skip_any = true;
                }
                if let Some(bytes) =
                    input::encode_key(*key, *m, mode.contains(TermMode::APP_CURSOR))
                {
                    if m.alt && !m.ctrl && bytes.len() == 2 && bytes[0] == 0x1b {
                        skip_text = Some(bytes[1] as char);
                    }
                    out.extend_from_slice(&bytes);
                    typed = true;
                }
            }
            Event::Paste(text) => requests.push(TerminalRequest::PasteText(text.clone())),
            _ => {}
        }
    }

    // ----- mouse -------------------------------------------------------------
    let display_offset = sess.term.lock().grid().display_offset();
    let cell_at = |pos: Pos2| -> (usize, usize, Side) {
        let x = ((pos.x - inner.left()) / cell_w).max(0.0);
        let y = ((pos.y - inner.top()) / cell_h).max(0.0);
        let col = (x.floor() as usize).min(cols as usize - 1);
        let row = (y.floor() as usize).min(rows as usize - 1);
        let side = if x.fract() < 0.5 {
            Side::Left
        } else {
            Side::Right
        };
        (col, row, side)
    };
    let to_point =
        |col: usize, row: usize| Point::new(Line(row as i32 - display_offset as i32), Column(col));

    let shift_held = ui.input(|i| i.modifiers.shift);
    let mouse_mode = mode.intersects(TermMode::MOUSE_MODE) && !shift_held && connected;
    let sgr = mode.contains(TermMode::SGR_MOUSE);
    let utf8 = mode.contains(TermMode::UTF8_MOUSE);

    // Holding Ctrl over a web address shows it can be opened.
    let hover_url = if !mouse_mode && resp.hovered() && ui.input(|i| i.modifiers.command) {
        resp.hover_pos().and_then(|p| {
            let (c, r, _) = cell_at(p);
            links::at(&sess.term.lock(), to_point(c, r)).filter(|h| h.kind == links::Kind::Url)
        })
    } else {
        None
    };
    if hover_url.is_some() {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let mut open_menu = None;

    if mouse_mode {
        let all_events = ui.input(|i| i.events.clone());
        for ev in &all_events {
            match ev {
                Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers,
                } => {
                    let tb = match button {
                        PointerButton::Primary => TermButton::Left,
                        PointerButton::Secondary => TermButton::Right,
                        PointerButton::Middle => TermButton::Middle,
                        _ => continue,
                    };
                    if *pressed && !inner.contains(*pos) {
                        continue;
                    }
                    if !*pressed && mem.mouse_down != Some(tb) {
                        continue;
                    }
                    let (c, r, _) = cell_at(*pos);
                    let action = if *pressed {
                        mem.mouse_down = Some(tb);
                        MouseAction::Press
                    } else {
                        mem.mouse_down = None;
                        MouseAction::Release
                    };
                    if let Some(b) =
                        input::encode_mouse(Some(tb), action, c, r, *modifiers, sgr, utf8)
                    {
                        out.extend(b);
                    }
                    mem.last_cell = Some((c, r));
                }
                Event::PointerMoved(pos) => {
                    let any = mode.contains(TermMode::MOUSE_MOTION);
                    let drag = mode.contains(TermMode::MOUSE_DRAG) && mem.mouse_down.is_some();
                    if (any || drag) && inner.contains(*pos) {
                        let (c, r, _) = cell_at(*pos);
                        if mem.last_cell != Some((c, r)) {
                            mem.last_cell = Some((c, r));
                            let m = ui.input(|i| i.modifiers);
                            if let Some(b) = input::encode_mouse(
                                mem.mouse_down,
                                MouseAction::Motion,
                                c,
                                r,
                                m,
                                sgr,
                                utf8,
                            ) {
                                out.extend(b);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    } else {
        // Local selection.
        if resp.triple_clicked() || resp.double_clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let (c, r, side) = cell_at(pos);
                let ty = if resp.triple_clicked() {
                    SelectionType::Lines
                } else {
                    SelectionType::Semantic
                };
                let mut t = sess.term.lock();
                let point = to_point(c, r);
                let mut sel = Selection::new(ty, point, side);
                sel.update(point, side);
                t.selection = Some(sel);
            }
            if ts.copy_on_select {
                requests.push(TerminalRequest::Copy(selection_text(sess)));
            }
        } else if resp.drag_started_by(PointerButton::Primary) {
            if let Some(origin) = ui.input(|i| i.pointer.press_origin()) {
                let (c, r, side) = cell_at(origin);
                // Alt+drag selects a rectangle.
                let ty = if ui.input(|i| i.modifiers.alt) {
                    SelectionType::Block
                } else {
                    SelectionType::Simple
                };
                sess.term.lock().selection = Some(Selection::new(ty, to_point(c, r), side));
            }
        } else if resp.dragged_by(PointerButton::Primary) {
            if let Some(pos) = resp.interact_pointer_pos() {
                let (c, r, side) = cell_at(pos);
                if let Some(sel) = sess.term.lock().selection.as_mut() {
                    sel.update(to_point(c, r), side);
                }
                // Auto-scroll when dragging above or below the grid.
                if pos.y < inner.top() {
                    sess.term.lock().scroll_display(Scroll::Delta(1));
                } else if pos.y > inner.bottom() {
                    sess.term.lock().scroll_display(Scroll::Delta(-1));
                }
            }
        } else if resp.drag_stopped() && ts.copy_on_select {
            requests.push(TerminalRequest::Copy(selection_text(sess)));
        } else if resp.clicked() {
            match &hover_url {
                Some(h) => requests.push(TerminalRequest::OpenUrl(h.text.clone())),
                None => sess.term.lock().selection = None,
            }
        }

        if ts.middle_click_paste {
            // Sent by the windowing layer on Linux (primary selection).
            for e in ui.input(|i| i.events.clone()) {
                if let Event::MiddleClickPaste { pos, text } = e {
                    if resp.contains_pointer() && rect.contains(pos) {
                        resp.request_focus();
                        requests.push(TerminalRequest::PasteText(text));
                    }
                }
            }
        }

        if resp.secondary_clicked() {
            match ts.right_click {
                RightClick::Menu => {
                    open_menu = Some(resp.interact_pointer_pos().and_then(|p| {
                        let (c, r, _) = cell_at(p);
                        links::at(&sess.term.lock(), to_point(c, r))
                    }));
                }
                RightClick::CopyOrPaste if has_selection(sess) => {
                    requests.push(TerminalRequest::Copy(selection_text(sess)));
                    sess.term.lock().selection = None;
                }
                _ => {
                    resp.request_focus();
                    requests.push(TerminalRequest::Paste);
                }
            }
        }
    }

    // ----- wheel ----------------------------------------------------------------
    // Ctrl+wheel zooms (when enabled) instead of scrolling; the caller
    // applies the change, so the terminal only sees its new size.
    let mut zoom_steps = 0;
    if resp.hovered() && ts.zoom.mouse_wheel {
        let notches: f32 = ui.input(|i| {
            i.events
                .iter()
                .map(|e| match e {
                    Event::MouseWheel {
                        unit,
                        delta,
                        modifiers,
                        ..
                    } if modifiers.command => match unit {
                        egui::MouseWheelUnit::Point => delta.y / 50.0,
                        _ => delta.y,
                    },
                    _ => 0.0,
                })
                .sum()
        });
        mem.zoom_acc += notches;
        let n = mem.zoom_acc.trunc() as i32;
        if n != 0 {
            mem.zoom_acc -= n as f32;
            zoom_steps = n.clamp(-4, 4);
        }
    }
    if resp.hovered() {
        let zoom_wheel = ts.zoom.mouse_wheel;
        let lines: f32 = ui.input(|i| {
            i.events
                .iter()
                .map(|e| match e {
                    Event::MouseWheel { modifiers, .. } if zoom_wheel && modifiers.command => 0.0,
                    Event::MouseWheel { unit, delta, .. } => match unit {
                        egui::MouseWheelUnit::Line => delta.y,
                        egui::MouseWheelUnit::Page => delta.y * rows as f32,
                        egui::MouseWheelUnit::Point => delta.y / cell_h,
                    },
                    _ => 0.0,
                })
                .sum()
        });
        mem.wheel_acc += lines;
        let n = mem.wheel_acc.trunc() as i32;
        if n != 0 {
            mem.wheel_acc -= n as f32;
            if mouse_mode {
                let pos = resp.hover_pos().unwrap_or(inner.center());
                let (c, r, _) = cell_at(pos);
                let btn = if n > 0 {
                    TermButton::WheelUp
                } else {
                    TermButton::WheelDown
                };
                let m = ui.input(|i| i.modifiers);
                for _ in 0..n.abs().min(MAX_WHEEL_LINES) {
                    if let Some(b) =
                        input::encode_mouse(Some(btn), MouseAction::Press, c, r, m, sgr, utf8)
                    {
                        out.extend(b);
                    }
                }
            } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) && connected
            {
                let key = if n > 0 { Key::ArrowUp } else { Key::ArrowDown };
                for _ in 0..n.abs().min(MAX_WHEEL_LINES) {
                    if let Some(b) =
                        input::encode_key(key, Modifiers::NONE, mode.contains(TermMode::APP_CURSOR))
                    {
                        out.extend(b);
                    }
                }
            } else {
                sess.term.lock().scroll_display(Scroll::Delta(n));
            }
        }
    }

    if !out.is_empty() && connected {
        if typed {
            let mut t = sess.term.lock();
            t.scroll_display(Scroll::Bottom);
            t.selection = None;
        }
        sess.write(out);
    }
    ui.data_mut(|d| d.insert_temp(id, mem));

    // ----- scrollbar ------------------------------------------------------------
    // A strip along the right edge: drag the thumb, click the track to page.
    // Registered after the terminal's own response, so it wins the hit test
    // there and a drag on it never starts a selection.
    let (history, offset0) = {
        let t = sess.term.lock();
        (t.grid().history_size(), t.grid().display_offset())
    };
    let track = scrollbar_track(rect);
    let mut sb_active = false;
    if history > 0 {
        let strip = Rect::from_min_max(Pos2::new(track.left() - 6.0, rect.top()), rect.max);
        let sb = ui.interact(strip, id.with("sb_hit"), Sense::click_and_drag());
        let thumb = scrollbar_thumb(track, history, offset0, rows as usize);
        let grab_id = id.with("sb_grab");
        if sb.hovered() || sb.dragged() {
            ctx.set_cursor_icon(egui::CursorIcon::Default);
        }
        if sb.drag_started_by(PointerButton::Primary) {
            if let Some(p) = ui.input(|i| i.pointer.press_origin()) {
                // Grabbing the track jumps the thumb's middle to the pointer.
                let grab = if thumb.y_range().contains(p.y) {
                    p.y - thumb.top()
                } else {
                    thumb.height() / 2.0
                };
                ctx.data_mut(|d| d.insert_temp(grab_id, grab));
            }
        }
        if sb.dragged_by(PointerButton::Primary) {
            if let Some(p) = sb.interact_pointer_pos() {
                let grab = ctx
                    .data(|d| d.get_temp::<f32>(grab_id))
                    .unwrap_or(thumb.height() / 2.0);
                let want = offset_for_thumb_top(track, thumb.height(), history, p.y - grab);
                let delta = want as i32 - offset0 as i32;
                if delta != 0 {
                    sess.term.lock().scroll_display(Scroll::Delta(delta));
                }
            }
        } else if sb.clicked() {
            if let Some(p) = sb.interact_pointer_pos() {
                if p.y < thumb.top() {
                    sess.term.lock().scroll_display(Scroll::PageUp);
                } else if p.y > thumb.bottom() {
                    sess.term.lock().scroll_display(Scroll::PageDown);
                }
            }
        }
        sb_active = sb.hovered() || sb.dragged();
    }

    // ----- paint ----------------------------------------------------------------
    let painter = ui.painter_at(rect);
    let ppp = ctx.pixels_per_point();
    let default_bg = theme.background;
    painter.rect_filled(rect, CornerRadius::ZERO, default_bg.to_color32());

    let time = ui.input(|i| i.time);
    let blink_on = !ts.cursor_blink || !focused || (time * 1.6) as i64 % 2 == 0;
    if ts.cursor_blink && focused {
        let period = 1.0 / 1.6;
        let next = period - (time % period);
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(next.max(0.05)));
    }

    let term = sess.term.lock();
    // Find-bar matches on screen: all of them tinted, the current one solid.
    let (matches, current_match) = match sess.search.as_mut() {
        Some(s) => (s.visible_matches(&term), s.current.clone()),
        None => (Vec::new(), None),
    };
    let match_bg = theme.ansi[3];
    let current_bg = theme.ansi[11];
    let current_fg = if theme.background.luminance() < theme.foreground.luminance() {
        theme.background
    } else {
        theme.foreground
    };
    let content = term.renderable_content();
    let pal = Palette {
        theme,
        colors: content.colors,
    };
    let offset = content.display_offset as i32;
    let selection = content.selection;
    let cursor = content.cursor;
    let sel_bg = theme.selection_bg();
    let sel_fg = theme.selection_fg();

    let mut row_cells: Vec<PaintCell> = Vec::with_capacity(cols as usize);
    let mut current_row: Option<usize> = None;
    let origin = inner.min;
    let row_y = |row: usize| origin.y + row as f32 * cell_h;
    let col_x = |col: usize| origin.x + col as f32 * cell_w;
    // Text is vertically centred in the (possibly taller) row.
    let text_dy = ((cell_h - row_h) / 2.0).max(0.0);

    let flush_row = |row: usize, cells: &mut Vec<PaintCell>| {
        let y = row_y(row);
        // Backgrounds, merged.
        let mut i = 0;
        while i < cells.len() {
            let bg = cells[i].bg;
            let start = cells[i].col;
            let mut end = start + if cells[i].wide { 2 } else { 1 };
            let mut j = i + 1;
            while j < cells.len() && cells[j].bg == bg && cells[j].col == end {
                end = cells[j].col + if cells[j].wide { 2 } else { 1 };
                j += 1;
            }
            if bg != default_bg {
                painter.rect_filled(
                    Rect::from_min_max(
                        Pos2::new(col_x(start), y),
                        Pos2::new(col_x(end), y + cell_h),
                    ),
                    CornerRadius::ZERO,
                    bg.to_color32(),
                );
            }
            i = j;
        }
        // Text runs.
        let mut i = 0;
        while i < cells.len() {
            let cell = &cells[i];
            let simple = |c: &PaintCell| c.c.is_ascii() && !c.wide && c.zerowidth.is_none();
            if !simple(cell) {
                let w = cell_w * if cell.wide { 2.0 } else { 1.0 };
                let cell_rect =
                    Rect::from_min_size(Pos2::new(col_x(cell.col), y), Vec2::new(w, cell_h));
                if term_glyphs::draw(&painter, cell_rect, cell.c, cell.style.fg.to_color32(), ppp) {
                    i += 1;
                    continue;
                }
                if fonts::needs_fallback(cell.c) {
                    fonts::ensure_fallback(&ctx);
                }
                let mut s = String::new();
                s.push(cell.c);
                if let Some(z) = &cell.zerowidth {
                    s.push_str(z);
                }
                paint_text(
                    &painter,
                    Pos2::new(col_x(cell.col), y + text_dy),
                    &s,
                    &tf,
                    cell.style,
                    cell_w * if cell.wide { 2.0 } else { 1.0 },
                    cell_h,
                    y,
                );
                i += 1;
                continue;
            }
            let style = cell.style;
            let start = cell.col;
            let mut s = String::new();
            let mut j = i;
            // Without ligatures, two punctuation characters (`=>`, `!=`) are
            // never shaped together.
            let punct = |c: char| c.is_ascii_punctuation();
            while j < cells.len()
                && simple(&cells[j])
                && cells[j].style == style
                && cells[j].col == start + s.len()
                && (ligatures || !(punct(cells[j].c) && s.ends_with(punct)))
            {
                s.push(cells[j].c);
                j += 1;
            }
            let visible = s.chars().any(|c| c != ' ');
            if visible || style.underline || style.strike {
                paint_text(
                    &painter,
                    Pos2::new(col_x(start), y + text_dy),
                    &s,
                    &tf,
                    style,
                    cell_w * s.len() as f32,
                    cell_h,
                    y,
                );
            }
            i = j;
        }
        cells.clear();
    };

    for indexed in content.display_iter {
        let vrow = indexed.point.line.0 + offset;
        if vrow < 0 || vrow >= rows as i32 {
            continue;
        }
        let vrow = vrow as usize;
        if current_row != Some(vrow) {
            if let Some(r) = current_row {
                flush_row(r, &mut row_cells);
            }
            current_row = Some(vrow);
        }
        let cell = indexed.cell;
        let flags = cell.flags;
        if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            continue;
        }
        let (mut fg, mut bg) = cell_colors(&pal, cell);
        if selection.is_some_and(|s| s.contains(indexed.point)) {
            bg = sel_bg;
            fg = sel_fg;
        } else if current_match
            .as_ref()
            .is_some_and(|m| m.contains(&indexed.point))
        {
            bg = current_bg;
            fg = current_fg;
        } else if !matches.is_empty() && matches.iter().any(|m| m.contains(&indexed.point)) {
            bg = bg.mix(match_bg, 0.45);
        }
        let c = if cell.c == '\t' || cell.c.is_control() {
            ' '
        } else {
            cell.c
        };
        row_cells.push(PaintCell {
            col: indexed.point.column.0,
            c,
            zerowidth: cell
                .zerowidth()
                .filter(|z| !z.is_empty())
                .map(|z| z.iter().collect()),
            wide: flags.contains(Flags::WIDE_CHAR),
            bg,
            style: Style {
                fg,
                bold: flags.contains(Flags::BOLD),
                italic: flags.contains(Flags::ITALIC),
                underline: flags.intersects(Flags::ALL_UNDERLINES),
                strike: flags.contains(Flags::STRIKEOUT),
            },
        });
    }
    if let Some(r) = current_row {
        flush_row(r, &mut row_cells);
    }

    if let Some(h) = &hover_url {
        for l in h.start.line.0..=h.end.line.0 {
            let row = l + offset;
            if row < 0 || row >= rows as i32 {
                continue;
            }
            let a = if l == h.start.line.0 {
                h.start.column.0
            } else {
                0
            };
            let b = if l == h.end.line.0 {
                h.end.column.0 + 1
            } else {
                cols as usize
            };
            painter.hline(
                col_x(a)..=col_x(b),
                row_y(row as usize) + cell_h - 1.5,
                Stroke::new(1.0, theme.foreground.to_color32()),
            );
        }
    }

    // Cursor.
    let crow = cursor.point.line.0 + offset;
    if cursor.shape != CursorShape::Hidden && crow >= 0 && crow < rows as i32 && blink_on {
        let x = col_x(cursor.point.column.0);
        let y = row_y(crow as usize);
        let wide = term.grid()[cursor.point].flags.contains(Flags::WIDE_CHAR);
        let w = cell_w * if wide { 2.0 } else { 1.0 };
        let cell_rect = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, cell_h));
        let color = theme.cursor_color().to_color32();
        let shape = match (cursor.shape, ts.cursor_style) {
            (CursorShape::Block, CursorStyle::Beam) => CursorShape::Beam,
            (CursorShape::Block, CursorStyle::Underline) => CursorShape::Underline,
            (s, _) => s,
        };
        if !focused {
            painter.rect_stroke(
                cell_rect.shrink(0.5),
                CornerRadius::ZERO,
                Stroke::new(1.0, color),
                StrokeKind::Inside,
            );
        } else {
            match shape {
                CursorShape::Beam => {
                    painter.rect_filled(
                        Rect::from_min_size(cell_rect.min, Vec2::new(2.0, cell_h)),
                        CornerRadius::ZERO,
                        color,
                    );
                }
                CursorShape::Underline => {
                    painter.rect_filled(
                        Rect::from_min_size(Pos2::new(x, y + cell_h - 2.0), Vec2::new(w, 2.0)),
                        CornerRadius::ZERO,
                        color,
                    );
                }
                CursorShape::HollowBlock => {
                    painter.rect_stroke(
                        cell_rect.shrink(0.5),
                        CornerRadius::ZERO,
                        Stroke::new(1.0, color),
                        StrokeKind::Inside,
                    );
                }
                _ => {
                    painter.rect_filled(cell_rect, CornerRadius::ZERO, color);
                    let ch = term.grid()[cursor.point].c;
                    if ch != ' ' && !ch.is_control() {
                        let style = Style {
                            fg: theme.cursor_text_color(),
                            bold: false,
                            italic: false,
                            underline: false,
                            strike: false,
                        };
                        paint_text(
                            &painter,
                            Pos2::new(x, y + text_dy),
                            &ch.to_string(),
                            &tf,
                            style,
                            w,
                            cell_h,
                            y,
                        );
                    }
                }
            }
        }
        if focused {
            ctx.output_mut(|o| {
                o.ime = Some(egui::output::IMEOutput {
                    purpose: egui::IMEPurpose::Terminal,
                    rect,
                    cursor_rect: cell_rect,
                    should_interrupt_composition: false,
                })
            });
        }
    }

    let history = term.grid().history_size();
    let offset_now = term.grid().display_offset();

    // Line arrival times (also recorded while the gutter is hidden, so
    // turning it on shows times for lines already on screen).
    let alt_screen = mode.contains(TermMode::ALT_SCREEN);
    if !alt_screen {
        let cursor_abs = history as i64 + cursor.point.line.0 as i64;
        let keep_from = cursor_abs - (ts.scrollback_lines as i64 + rows as i64);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        sess.line_clock.observe(cursor_abs, keep_from, now);
    }
    if gutter_chars > 0 && !alt_screen {
        let gutter_color = theme.foreground.mix(theme.background, 0.55).to_color32();
        for row in 0..rows as usize {
            let line = row as i64 - offset_now as i64;
            let abs = history as i64 + line;
            let mut text = String::new();
            if ts.gutter_timestamps {
                match sess.line_clock.get(abs) {
                    Some(t) => {
                        text.push_str(&format!("[{}] ", crate::utils::time::format_clock(t)))
                    }
                    None => text.push_str("           "),
                }
            }
            if ts.gutter_line_numbers {
                text.push_str(&format!("{:>6} ", abs + 1));
            }
            painter.text(
                Pos2::new(gutter_left, row_y(row) + text_dy),
                Align2::LEFT_TOP,
                text,
                font.clone(),
                gutter_color,
            );
        }
    }

    // Overlay scrollbar (6 px): fades in while scrolled back, while the
    // pointer is near the right edge, and briefly after scrolling.
    let now = ui.input(|i| i.time);
    let sb_id = id.with("scrollbar");
    let (last_offset, last_change) = ctx
        .data(|d| d.get_temp::<(usize, f64)>(sb_id))
        .unwrap_or((offset_now, f64::MIN));
    let last_change = if last_offset != offset_now {
        now
    } else {
        last_change
    };
    ctx.data_mut(|d| d.insert_temp(sb_id, (offset_now, last_change)));
    let near_edge = ui
        .input(|i| i.pointer.hover_pos())
        .is_some_and(|p| rect.contains(p) && p.x > rect.right() - 16.0);
    let recent = now - last_change < 1.0;
    let show_bar = history > 0 && (offset_now > 0 || near_edge || recent || sb_active);
    let alpha = ctx.animate_bool_with_time(sb_id.with("fade"), show_bar, 0.15);
    if recent {
        ctx.request_repaint_after(std::time::Duration::from_millis(1050));
    }
    if alpha > 0.0 && history > 0 {
        let thumb = scrollbar_thumb(track, history, offset_now, rows as usize);
        let fg = theme.foreground.to_color32();
        if sb_active {
            // Hovered or dragged: a faint track and a wider, stronger thumb.
            painter.rect_filled(
                track.expand2(Vec2::new(2.0, 0.0)),
                CornerRadius::same(super::tokens::radius::CONTROL),
                fg.gamma_multiply(0.06 * alpha),
            );
        }
        let thumb = if sb_active {
            thumb.expand2(Vec2::new(2.0, 0.0))
        } else {
            thumb
        };
        painter.rect_filled(
            thumb,
            CornerRadius::same(super::tokens::radius::CONTROL),
            fg.gamma_multiply(if sb_active { 0.5 } else { 0.32 } * alpha),
        );
    }
    if offset_now > 0 {
        painter.text(
            Pos2::new(rect.right() - 14.0, rect.top() + 6.0),
            Align2::RIGHT_TOP,
            format!("{offset_now} lines up · Shift+End to return"),
            super::style::font_meta(ui),
            theme.foreground.to_color32().gamma_multiply(0.6),
        );
    }
    drop(term);

    TerminalOutput {
        focused,
        requests,
        response: resp,
        open_menu,
        zoom_steps,
    }
}

/// Fonts and spacing of the terminal text.
struct TextFaces {
    regular: FontId,
    bold: FontId,
    /// `bold` is a real bold face.
    real_bold: bool,
    /// Extra pixels after each character.
    spacing: f32,
}

#[allow(clippy::too_many_arguments)]
fn paint_text(
    painter: &egui::Painter,
    pos: Pos2,
    text: &str,
    tf: &TextFaces,
    style: Style,
    width: f32,
    cell_h: f32,
    row_top: f32,
) {
    let color = style.fg.to_color32();
    let font = if style.bold { &tf.bold } else { &tf.regular };
    let galley = if style.italic || tf.spacing != 0.0 {
        let mut job = egui::text::LayoutJob::default();
        job.append(
            text,
            0.0,
            egui::TextFormat {
                font_id: font.clone(),
                color,
                italics: style.italic,
                extra_letter_spacing: tf.spacing,
                ..Default::default()
            },
        );
        painter.layout_job(job)
    } else {
        painter.layout_no_wrap(text.to_string(), font.clone(), color)
    };
    if style.bold && !tf.real_bold {
        // No bold face (built-in or installed font without one): overstrike.
        painter.galley(pos + Vec2::new(0.6, 0.0), galley.clone(), color);
    }
    painter.galley(pos, galley, color);
    if style.underline {
        let y = row_top + cell_h - 1.5;
        painter.line_segment(
            [Pos2::new(pos.x, y), Pos2::new(pos.x + width, y)],
            Stroke::new(1.0, color),
        );
    }
    if style.strike {
        let y = row_top + cell_h / 2.0;
        painter.line_segment(
            [Pos2::new(pos.x, y), Pos2::new(pos.x + width, y)],
            Stroke::new(1.0, color),
        );
    }
}

fn is_printable_key(key: Key) -> bool {
    !matches!(
        key,
        Key::Enter
            | Key::Tab
            | Key::Backspace
            | Key::Escape
            | Key::ArrowUp
            | Key::ArrowDown
            | Key::ArrowLeft
            | Key::ArrowRight
            | Key::Home
            | Key::End
            | Key::Insert
            | Key::Delete
            | Key::PageUp
            | Key::PageDown
            | Key::F1
            | Key::F2
            | Key::F3
            | Key::F4
            | Key::F5
            | Key::F6
            | Key::F7
            | Key::F8
            | Key::F9
            | Key::F10
            | Key::F11
            | Key::F12
    )
}

fn to_ansi_rgb(c: Rgb) -> alacritty_terminal::vte::ansi::Rgb {
    alacritty_terminal::vte::ansi::Rgb {
        r: c.0,
        g: c.1,
        b: c.2,
    }
}

/// The scrollbar's track: a thin strip inside the right edge of `rect`.
fn scrollbar_track(rect: Rect) -> Rect {
    let w = super::tokens::size::SCROLLBAR;
    Rect::from_min_max(
        Pos2::new(rect.right() - w - 2.0, rect.top() + 2.0),
        Pos2::new(rect.right() - 2.0, rect.bottom() - 2.0),
    )
}

/// The thumb for a view `offset` lines above the bottom of a buffer with
/// `history` lines of scrollback and `rows` visible lines: at the top of the
/// track when scrolled all the way back, at the bottom when following output.
fn scrollbar_thumb(track: Rect, history: usize, offset: usize, rows: usize) -> Rect {
    let total = (history + rows).max(1) as f32;
    let h = (rows as f32 / total * track.height())
        .max(24.0)
        .min(track.height());
    let frac = if history == 0 {
        1.0
    } else {
        1.0 - offset.min(history) as f32 / history as f32
    };
    let top = track.top() + frac * (track.height() - h);
    Rect::from_min_size(Pos2::new(track.left(), top), Vec2::new(track.width(), h))
}

/// The display offset that puts the thumb (of height `thumb_h`) at `top`.
fn offset_for_thumb_top(track: Rect, thumb_h: f32, history: usize, top: f32) -> usize {
    let span = (track.height() - thumb_h).max(1.0);
    let frac = ((top - track.top()) / span).clamp(0.0, 1.0);
    ((1.0 - frac) * history as f32).round() as usize
}

#[cfg(test)]
mod scrollbar_tests {
    use super::*;

    fn track() -> Rect {
        Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(6.0, 500.0))
    }

    #[test]
    fn thumb_spans_the_whole_track() {
        let t = track();
        // Following output: the thumb touches the bottom of the track.
        let bottom = scrollbar_thumb(t, 5000, 0, 40);
        assert!((bottom.bottom() - t.bottom()).abs() < 0.01, "{bottom:?}");
        // All the way back: the top.
        let top = scrollbar_thumb(t, 5000, 5000, 40);
        assert!((top.top() - t.top()).abs() < 0.01, "{top:?}");
        // Halfway back: the middle.
        let mid = scrollbar_thumb(t, 5000, 2500, 40);
        assert!((mid.center().y - t.center().y).abs() < 1.0, "{mid:?}");
    }

    #[test]
    fn thumb_stays_grabbable() {
        let th = scrollbar_thumb(track(), 1_000_000, 0, 30);
        assert!(th.height() >= 24.0);
    }

    #[test]
    fn dragging_the_thumb_round_trips() {
        let t = track();
        for offset in [0, 1, 17, 2500, 4999, 5000] {
            let th = scrollbar_thumb(t, 5000, offset, 40);
            let back = offset_for_thumb_top(t, th.height(), 5000, th.top());
            assert_eq!(back, offset);
        }
        // Past either end clamps.
        assert_eq!(offset_for_thumb_top(t, 30.0, 5000, -100.0), 5000);
        assert_eq!(offset_for_thumb_top(t, 30.0, 5000, 900.0), 0);
    }
}
