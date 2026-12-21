//! Diagnostics window: memory, CPU and resource counters. Sampling only
//! happens while the window is open, so it costs nothing otherwise.

use crate::app::NexTermApp;
use crate::core::session::Protocol;
use crate::core::workspace::TabKind;
use crate::sftp::transfer::JobState;
use crate::terminal::session::ConnState;
use crate::utils::process_stats::format_bytes;
use alacritty_terminal::grid::Dimensions;
use eframe::egui::{self, RichText};
use std::time::Duration;

/// Everything the window shows, as label/value pairs (also used for "Copy").
fn rows(app: &NexTermApp) -> Vec<(&'static str, String)> {
    let na = || "n/a".to_string();
    let mut ssh = 0;
    let mut sftp = 0;
    let mut ftp = 0;
    let mut local = 0;
    let mut connecting = 0;
    let mut scrollback = 0usize;
    for tab in app.workspace.tabs() {
        let Some(t) = app.terminals.get(&tab.id) else {
            continue;
        };
        if t.state == ConnState::Connected {
            let protocol = match tab.kind {
                TabKind::Session(id) => app.sessions.get(id).map(|s| s.protocol),
                TabKind::LocalShell => Some(Protocol::LocalShell),
                _ => None,
            };
            match protocol {
                Some(Protocol::Ssh) => ssh += 1,
                Some(Protocol::Sftp) => sftp += 1,
                Some(p) if p.is_ftp_based() => ftp += 1,
                Some(Protocol::LocalShell) => local += 1,
                _ => {}
            }
        } else if t.state.is_open() {
            connecting += 1;
        }
        scrollback += t.term.lock().grid().history_size();
    }
    let running = app
        .transfers
        .jobs
        .iter()
        .filter(|j| j.state == JobState::Running)
        .count();
    let queued = app
        .transfers
        .jobs
        .iter()
        .filter(|j| j.state == JobState::Queued)
        .count();
    let tasks = match crate::ssh::runtime_if_started() {
        Some(rt) => {
            let m = rt.metrics();
            format!(
                "{} network task(s) on {} worker thread(s)",
                m.num_alive_tasks(),
                m.num_workers()
            )
        }
        None => "network runtime not started".into(),
    };
    let terminals = app.terminals.len();
    vec![
        (
            "Memory (RSS)",
            app.stats.rss_bytes.map(format_bytes).unwrap_or_else(na),
        ),
        (
            "Peak memory",
            app.stats
                .peak_rss_bytes
                .map(format_bytes)
                .unwrap_or_else(na),
        ),
        (
            "CPU (process)",
            app.stats
                .cpu_percent
                .map(|c| format!("{c:.1} %"))
                .unwrap_or_else(|| "measuring…".into()),
        ),
        (
            "UI frame time",
            app.view
                .frame_cpu_ms
                .map(|ms| format!("{ms:.2} ms"))
                .unwrap_or_else(na),
        ),
        (
            "Startup",
            app.view
                .startup_time
                .map(|d| format!("{} ms to first frame", d.as_millis()))
                .unwrap_or_else(na),
        ),
        ("Open tabs", app.workspace.len().to_string()),
        ("Open terminal tabs", terminals.to_string()),
        (
            "Active connections",
            format!(
                "SSH {ssh} · SFTP {sftp} · FTP {ftp} · local {local}{}",
                if connecting > 0 {
                    format!(" · {connecting} connecting")
                } else {
                    String::new()
                }
            ),
        ),
        (
            "Active transfers",
            format!("{running} running, {queued} queued"),
        ),
        ("Background tasks", tasks),
        (
            "Scrollback held",
            format!(
                "{scrollback} line(s) (limit {} per terminal)",
                app.settings.terminal.scrollback_lines
            ),
        ),
        ("Saved sessions", app.sessions.len().to_string()),
        ("Themes loaded", app.themes.len().to_string()),
    ]
}

pub fn show(ctx: &egui::Context, app: &mut NexTermApp) {
    if !app.view.show_diagnostics {
        return;
    }
    app.stats.refresh_every(Duration::from_secs(1));
    ctx.request_repaint_after(Duration::from_secs(1));
    let chrome = app.chrome;
    let rows = rows(app);
    let mut open = true;
    egui::Window::new("Diagnostics")
        .open(&mut open)
        .resizable(false)
        .collapsible(true)
        .default_width(360.0)
        .show(ctx, |ui| {
            egui::Grid::new("diag_grid")
                .num_columns(2)
                .spacing([20.0, 6.0])
                .show(ui, |ui| {
                    for (k, v) in &rows {
                        ui.label(RichText::new(*k).color(chrome.text_secondary));
                        ui.label(RichText::new(v).monospace());
                        ui.end_row();
                    }
                });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui
                    .add(egui::Button::new((
                        super::icons::atom(super::icons::Icon::Copy),
                        "Copy",
                    )))
                    .clicked()
                {
                    let text: String = rows.iter().map(|(k, v)| format!("{k}: {v}\n")).collect();
                    ui.ctx().copy_text(format!(
                        "NexTerm {} diagnostics\n{text}",
                        crate::APP_VERSION
                    ));
                }
                ui.label(
                    RichText::new(
                        "Refreshes every second while open. Otherwise the UI only redraws on \
                         input or output.",
                    )
                    .small()
                    .color(chrome.text_secondary),
                );
            });
        });
    if !open {
        app.view.show_diagnostics = false;
    }
}
