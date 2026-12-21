//! Static terminal sample used to preview themes, fonts and cursor styles.
//!
//! This is deliberately *not* a terminal: it paints a fixed sample with the
//! same colour roles (ANSI 16, selection, cursor) the real renderer will use
//! in Phase 2, so theme changes can be judged before connecting anywhere.

use crate::core::settings::CursorStyle;
use crate::themes::palette::TerminalTheme;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Rect, Sense, Stroke, StrokeKind, Ui,
};

#[derive(Clone, Copy)]
enum C {
    Fg,
    Dim,
    Ansi(usize),
}

#[derive(Clone, Copy)]
struct Span(&'static str, C, bool);

const fn s(text: &'static str, c: C) -> Span {
    Span(text, c, false)
}
const fn b(text: &'static str, c: C) -> Span {
    Span(text, c, true)
}

const PROMPT: [Span; 4] = [
    b("deploy@prod-web-01", C::Ansi(2)),
    s(":", C::Fg),
    b("~/app", C::Ansi(4)),
    s("$ ", C::Fg),
];

fn sample() -> Vec<Vec<Span>> {
    let mut lines: Vec<Vec<Span>> = Vec::new();
    let mut l = PROMPT.to_vec();
    l.push(s("ls -la", C::Fg));
    lines.push(l);
    lines.push(vec![
        s("drwxr-xr-x  5 deploy www  4096 ", C::Fg),
        b("assets/", C::Ansi(4)),
    ]);
    lines.push(vec![
        s("-rwxr-xr-x  1 deploy www   812 ", C::Fg),
        b("deploy.sh", C::Ansi(2)),
    ]);
    lines.push(vec![
        s("-rw-r--r--  1 deploy www  2.1K ", C::Fg),
        s("nginx.conf", C::Fg),
    ]);
    lines.push(vec![
        s("lrwxrwxrwx  1 deploy www    18 ", C::Fg),
        b("current", C::Ansi(6)),
        s(" -> releases/42", C::Fg),
    ]);
    let mut l = PROMPT.to_vec();
    l.push(s("systemctl status nginx", C::Fg));
    lines.push(l);
    lines.push(vec![
        b("⏺", C::Ansi(2)),
        s(" nginx.service - A high performance web server", C::Fg),
    ]);
    lines.push(vec![
        s("     Active: ", C::Fg),
        b("active (running)", C::Ansi(10)),
        s(" since Mon 09:12 UTC", C::Dim),
    ]);
    lines.push(vec![
        s("  [", C::Dim),
        b("WARN", C::Ansi(3)),
        s("]  worker_connections near limit (972/1024)", C::Fg),
    ]);
    lines.push(vec![
        s("  [", C::Dim),
        b("ERROR", C::Ansi(1)),
        s("] upstream timed out while reading response", C::Fg),
    ]);
    lines.push(vec![
        s("  [", C::Dim),
        b("INFO", C::Ansi(5)),
        s("]  reloaded configuration in 12ms", C::Fg),
    ]);
    lines.push(PROMPT.to_vec());
    lines
}

pub struct PreviewOptions {
    pub font_size: f32,
    pub line_height: f32,
    pub cursor_style: CursorStyle,
}

/// Paints the sample into a frame of `size` (width is clamped to the space
/// available). Returns the allocated rectangle.
pub fn show(ui: &mut Ui, theme: &TerminalTheme, opts: &PreviewOptions, height: f32) -> Rect {
    let width = ui.available_width().max(120.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return rect;
    }
    let painter = ui.painter_at(rect);
    let bg = theme.background.to_color32();
    painter.rect_filled(rect, CornerRadius::same(super::tokens::radius::MENU), bg);

    let font = super::fonts::terminal_font(opts.font_size);
    let row_h = (opts.font_size * opts.line_height).round();
    let color = |c: C| -> Color32 {
        match c {
            C::Fg => theme.foreground.to_color32(),
            C::Dim => theme.foreground.mix(theme.background, 0.45).to_color32(),
            C::Ansi(i) => theme.ansi[i].to_color32(),
        }
    };

    let origin = rect.min + egui::vec2(14.0, 12.0);
    let lines = sample();
    let mut y = origin.y;
    let mut last_end = origin;
    for (li, line) in lines.iter().enumerate() {
        if y + row_h > rect.bottom() - 30.0 {
            break;
        }
        let mut x = origin.x;
        for span in line {
            let galley = painter.layout_no_wrap(span.0.to_string(), font.clone(), color(span.1));
            let w = galley.size().x;
            // Demonstrate selection on "nginx.conf".
            if li == 3 && span.0 == "nginx.conf" {
                painter.rect_filled(
                    Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, row_h)),
                    0.0,
                    theme.selection_bg().to_color32(),
                );
                let g2 = painter.layout_no_wrap(
                    span.0.to_string(),
                    font.clone(),
                    theme.selection_fg().to_color32(),
                );
                painter.galley(
                    egui::pos2(x, y + (row_h - g2.size().y) / 2.0),
                    g2,
                    Color32::WHITE,
                );
            } else {
                let gy = y + (row_h - galley.size().y) / 2.0;
                painter.galley(egui::pos2(x, gy), galley.clone(), Color32::WHITE);
                if span.2 {
                    // Faux bold: overdraw 1px to the right.
                    painter.galley(egui::pos2(x + 0.6, gy), galley, Color32::WHITE);
                }
            }
            x += w;
        }
        last_end = egui::pos2(x, y);
        y += row_h;
    }

    // Cursor after the final prompt.
    let cell_w = painter
        .layout_no_wrap("M".into(), font.clone(), Color32::WHITE)
        .size()
        .x;
    let cursor = theme.cursor_color().to_color32();
    let cell = Rect::from_min_size(last_end, egui::vec2(cell_w, row_h));
    let cursor_rect = match opts.cursor_style {
        CursorStyle::Block => cell,
        CursorStyle::Underline => Rect::from_min_max(
            egui::pos2(cell.left(), cell.bottom() - 2.0),
            cell.right_bottom(),
        ),
        CursorStyle::Beam => Rect::from_min_size(cell.min, egui::vec2(2.0, row_h)),
    };
    painter.rect_filled(cursor_rect, 0.0, cursor);

    // ANSI palette strip along the bottom.
    let strip_h = 14.0;
    let strip = Rect::from_min_max(
        egui::pos2(rect.left() + 14.0, rect.bottom() - strip_h - 10.0),
        egui::pos2(rect.right() - 14.0, rect.bottom() - 10.0),
    );
    let w = strip.width() / 16.0;
    for (i, color) in theme.ansi.iter().enumerate() {
        let r = Rect::from_min_size(
            egui::pos2(strip.left() + i as f32 * w, strip.top()),
            egui::vec2(w - 2.0, strip_h),
        );
        painter.rect_filled(r, CornerRadius::same(2), color.to_color32());
    }
    painter.text(
        egui::pos2(rect.right() - 14.0, rect.top() + 10.0),
        Align2::RIGHT_TOP,
        "preview",
        FontId::proportional(opts.font_size * 0.75),
        theme.foreground.mix(theme.background, 0.6).to_color32(),
    );
    painter.rect_stroke(
        rect,
        CornerRadius::same(super::tokens::radius::MENU),
        Stroke::new(
            1.0,
            theme.foreground.mix(theme.background, 0.85).to_color32(),
        ),
        StrokeKind::Inside,
    );
    rect
}

/// Small card thumbnail for the theme gallery.
pub fn thumbnail(ui: &Ui, rect: Rect, theme: &TerminalTheme) {
    let p = ui.painter_at(rect);
    p.rect_filled(
        rect,
        CornerRadius {
            nw: super::tokens::radius::MENU,
            ne: super::tokens::radius::MENU,
            sw: 0,
            se: 0,
        },
        theme.background.to_color32(),
    );
    let left = rect.left() + 10.0;
    let mut y = rect.top() + 10.0;
    let bars: [&[(usize, f32)]; 4] = [
        &[(2, 0.30), (99, 0.05), (4, 0.20)],
        &[(99, 0.55)],
        &[(4, 0.18), (2, 0.22), (6, 0.16)],
        &[(1, 0.14), (3, 0.30), (5, 0.12)],
    ];
    for row in bars {
        let mut x = left;
        for (c, frac) in row {
            let w = (rect.width() - 20.0) * frac;
            let col = if *c == 99 {
                theme.foreground.to_color32()
            } else {
                theme.ansi[*c].to_color32()
            };
            p.rect_filled(
                Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, 5.0)),
                CornerRadius::same(2),
                col,
            );
            x += w + 5.0;
        }
        y += 12.0;
    }
    // cursor
    p.rect_filled(
        Rect::from_min_size(egui::pos2(left, y), egui::vec2(7.0, 9.0)),
        0.0,
        theme.cursor_color().to_color32(),
    );
}
