//! Terminal render benchmark: streams `cat`-like output into a terminal and
//! times each frame of the terminal view (layout + tessellation), the CPU
//! work the window does per repaint. No window or GPU is needed.
//!
//! ```text
//! cargo run --release --example render_bench -- [frames] [lines per frame]
//! ```
//! Defaults: 600 frames, 400 new lines per frame (a fast `cat`), the default
//! font size (pass a whole number of px to override). Prints the mean and the
//! 95th percentile, with the gutter off and on.

use eframe::egui;
use rustermx::core::settings::AppSettings;
use rustermx::terminal::emulator::Feeder;
use rustermx::terminal::session::TerminalSession;
use std::time::Instant;

fn run(
    frames: usize,
    lines_per_frame: usize,
    font_size: Option<f32>,
    gutter: bool,
) -> (f64, f64, String) {
    let ctx = egui::Context::default();
    let theme = rustermx::themes::presets::builtin_themes()
        .into_iter()
        .find(|t| t.id == "kanagawa")
        .expect("kanagawa preset");
    let mut ts = AppSettings::defaults().terminal;
    if let Ok(f) = std::env::var("BENCH_FONT") {
        ts.font_family = f;
    }
    rustermx::ui::fonts::set_terminal_font(&ctx, &ts.font_family).expect("terminal font");
    if let Some(px) = font_size {
        ts.font_size = px;
    }
    ts.gutter_timestamps = gutter;
    ts.gutter_line_numbers = gutter;
    let mut sess = TerminalSession::new(None, ts.scrollback_lines as usize);
    let mut feeder = Feeder::default();
    let input = || egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 760.0),
        )),
        ..Default::default()
    };
    let mut n = 0usize;
    let mut times = Vec::with_capacity(frames);
    for frame in 0..frames + 20 {
        let mut chunk = Vec::new();
        for _ in 0..lines_per_frame {
            n += 1;
            chunk.extend_from_slice(
                format!(
                    "\x1b[32m{n:07}\x1b[0m drwxr-xr-x 2 user staff 4096 Dec 21 10:{:02} \x1b[1;34msome-directory-name-{n}\x1b[0m and some plain text\r\n",
                    n % 60
                )
                .as_bytes(),
            );
        }
        feeder.feed(&sess.term, &chunk);
        let started = Instant::now();
        let out = ctx.run_ui(input(), |ui| {
            rustermx::ui::terminal_view::show(ui, &mut sess, &theme, &ts, 1);
        });
        let _ = ctx.tessellate(out.shapes, out.pixels_per_point);
        // The first frames build the font atlas: not measured.
        if frame >= 20 {
            times.push(started.elapsed().as_secs_f64() * 1000.0);
        }
    }
    let font = rustermx::ui::fonts::terminal_font(ts.font_size);
    let (gw, rh) = ctx.fonts_mut(|f| (f.glyph_width(&font, 'M'), f.row_height(&font)));
    eprintln!("glyph {gw:.2} row {rh:.2} line_height {}", ts.line_height);
    times.sort_by(|a, b| a.total_cmp(b));
    let mean = times.iter().sum::<f64>() / times.len() as f64;
    let p95 = times[(times.len() as f64 * 0.95) as usize - 1];
    let grid = format!(
        "{}x{} cells at {} px",
        sess.size.cols, sess.size.rows, ts.font_size
    );
    (mean, p95, grid)
}

fn main() {
    let mut args = std::env::args().skip(1).map(|a| a.parse::<usize>().ok());
    let frames = args.next().flatten().unwrap_or(600);
    let lines = args.next().flatten().unwrap_or(400);
    let font_size = args.next().flatten().map(|px| px as f32);
    for gutter in [false, true] {
        let (mean, p95, grid) = run(frames, lines, font_size, gutter);
        println!(
            "gutter {:<3}: {grid}, {frames} frames, {lines} lines/frame: mean {mean:.2} ms, p95 {p95:.2} ms",
            if gutter { "on" } else { "off" }
        );
    }
}
