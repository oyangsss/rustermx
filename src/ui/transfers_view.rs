//! Transfer rows, shared by the file panel's transfer list and the Transfers
//! window (opened from the status bar).
//!
//! A row has a fixed height and two lines, painted inside its own rectangle
//! so nothing can overflow into the next row:
//!
//! ```text
//! ⇩ report.pdf  → C:\Users\me\Downloads\report.pdf         Done  [📁][↗][×]
//!   ━━━━━━━━━━━━━━━━━  1.2 MB / 3.4 MB · 2.1 MB/s · 12 s left
//! ```

use super::icons::{self, Icon};
use super::tokens::{radius, Tokens};
use crate::sftp::transfer::{Direction, Job, JobState, TransferQueue};
use crate::utils::process_stats::format_bytes;
use eframe::egui::{
    self, Align, Align2, CornerRadius, Layout, Pos2, Rect, Sense, Stroke, Ui, UiBuilder, Vec2,
};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// Height of one transfer row.
pub const ROW_H: f32 = 44.0;
/// Height of the transfer list's header line.
pub const HEADER_H: f32 = 28.0;

/// What a click on a row asked for.
#[derive(Debug, Clone, PartialEq)]
pub enum RowAction {
    Cancel(u64),
    Retry(u64),
    Remove(u64),
    ShowInFolder(PathBuf),
    Open(PathBuf),
}

/// Applies the queue actions; returns the ones for the file manager.
pub fn apply(q: &mut TransferQueue, actions: Vec<RowAction>) -> Vec<RowAction> {
    let mut rest = Vec::new();
    for a in actions {
        match a {
            RowAction::Cancel(id) => q.cancel(id),
            RowAction::Retry(id) => q.retry(id),
            RowAction::Remove(id) => q.remove(id),
            other => rest.push(other),
        }
    }
    rest
}

/// Runs "Show in folder" / "Open"; an error message for a toast.
pub fn run_local(action: &RowAction) -> Option<String> {
    let r = match action {
        RowAction::ShowInFolder(p) => crate::utils::reveal::show_in_folder(p),
        RowAction::Open(p) => crate::utils::reveal::open(p),
        _ => return None,
    };
    r.err()
        .map(|e| format!("Could not open the file manager: {e}"))
}

/// "1.2 MB / 3.4 MB · 2.1 MB/s · 12 s left" (and "file 3/40" for folders).
pub fn detail(job: &Job) -> String {
    let p = &job.progress;
    let (done, total) = (
        p.done.load(Ordering::Relaxed),
        p.total.load(Ordering::Relaxed),
    );
    let mut s = if total > 0 {
        format!("{} / {}", format_bytes(done), format_bytes(total))
    } else {
        format_bytes(done)
    };
    let files_total = p.files_total.load(Ordering::Relaxed);
    if job.is_dir && files_total > 0 {
        s.push_str(&format!(
            " · file {}/{}",
            p.files_done.load(Ordering::Relaxed),
            files_total
        ));
    }
    if job.state == JobState::Running {
        if let Some(speed) = job.speed() {
            s.push_str(&format!(" · {}/s", format_bytes(speed as u64)));
        }
        if let Some(eta) = job.eta() {
            s.push_str(&format!(" · {} left", format_eta(eta)));
        }
    }
    s
}

/// "12 s", "3 min", "1 h 5 min".
pub fn format_eta(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 {
        format!("{} s", s.max(1))
    } else if s < 3600 {
        format!("{} min", s.div_ceil(60))
    } else {
        format!("{} h {} min", s / 3600, (s % 3600) / 60)
    }
}

fn fraction(job: &Job) -> f32 {
    let p = &job.progress;
    let (done, total) = (
        p.done.load(Ordering::Relaxed),
        p.total.load(Ordering::Relaxed),
    );
    if job.state == JobState::Done {
        1.0
    } else if total > 0 {
        (done as f32 / total as f32).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Draws the rows of `jobs` (ids, in order) into `ui`, one below the other.
pub fn rows(ui: &mut Ui, q: &TransferQueue, ids: &[u64], t: &Tokens) -> Vec<RowAction> {
    let mut out = Vec::new();
    for id in ids {
        if let Some(job) = q.jobs.iter().find(|j| j.id == *id) {
            row(ui, job, t, &mut out);
        }
    }
    out
}

fn row(ui: &mut Ui, job: &Job, t: &Tokens, out: &mut Vec<RowAction>) {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, ROW_H), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = ui.painter_at(rect);
    if resp.hovered() {
        p.rect_filled(rect, CornerRadius::ZERO, t.bg_hover);
    }
    p.hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, t.border_subtle),
    );
    let (status, color) = match &job.state {
        JobState::Queued => ("Queued", t.text_muted),
        JobState::Running => ("", t.text_secondary),
        JobState::Waiting => ("Waiting for the connection", t.warn),
        JobState::Done => ("Done", t.ok),
        JobState::Cancelled => ("Cancelled", t.text_muted),
        JobState::Failed(_) => ("Failed", t.err),
    };
    let line1 = rect.top() + 14.0;
    let line2 = rect.top() + 31.0;
    let left = rect.left() + 10.0;
    let arrow = match job.direction {
        Direction::Upload => Icon::Upload,
        Direction::Download => Icon::Download,
    };
    icons::paint(
        &p,
        Rect::from_center_size(Pos2::new(left + 7.0, line1), Vec2::splat(14.0)),
        arrow,
        if matches!(job.state, JobState::Failed(_)) {
            t.err
        } else {
            t.text_secondary
        },
    );
    let text_x = left + 22.0;

    // Buttons on the right, vertically centred.
    let mut buttons: Vec<(Icon, &str, RowAction)> = Vec::new();
    let local = job.local.clone();
    match (&job.state, job.direction) {
        (s, _) if s.is_active() => buttons.push((Icon::Close, "Cancel", RowAction::Cancel(job.id))),
        (JobState::Done, Direction::Download) => {
            buttons.push((
                Icon::Folder,
                "Show in folder",
                RowAction::ShowInFolder(local.clone()),
            ));
            buttons.push((Icon::File, "Open", RowAction::Open(local)));
            buttons.push((
                Icon::Close,
                "Remove from the list",
                RowAction::Remove(job.id),
            ));
        }
        (JobState::Done, Direction::Upload) => {
            buttons.push((
                Icon::Close,
                "Remove from the list",
                RowAction::Remove(job.id),
            ));
        }
        _ => {
            let tip = if job.can_continue() {
                "Continue where it stopped"
            } else {
                "Retry"
            };
            buttons.push((Icon::Refresh, tip, RowAction::Retry(job.id)));
            buttons.push((
                Icon::Close,
                "Remove from the list",
                RowAction::Remove(job.id),
            ));
        }
    }
    let bw = super::tokens::size::ICON_BUTTON;
    let buttons_w = buttons.len() as f32 * (bw + 2.0) + 6.0;
    let btn_rect = Rect::from_min_max(
        Pos2::new(rect.right() - buttons_w, rect.center().y - bw / 2.0),
        Pos2::new(rect.right() - 6.0, rect.center().y + bw / 2.0),
    );
    let mut bui = ui.new_child(
        UiBuilder::new()
            .max_rect(btn_rect)
            .layout(Layout::right_to_left(Align::Center))
            .id_salt(("transfer_btns", job.id)),
    );
    bui.spacing_mut().item_spacing.x = 2.0;
    for (icon, tip, action) in buttons.into_iter().rev() {
        let r = if matches!(action, RowAction::Cancel(_)) {
            icons::icon_button_tinted(&mut bui, t, icon, tip, Some(t.err), false)
        } else {
            icons::icon_button(&mut bui, t, icon, tip)
        };
        if r.clicked() {
            out.push(action);
        }
    }

    // Line 1: name, destination (middle-truncated), status.
    let right = btn_rect.left() - 8.0;
    let meta = super::style::font_meta(ui);
    let status_w = if status.is_empty() {
        0.0
    } else {
        let g = p.layout_no_wrap(status.to_string(), meta.clone(), color);
        let w = g.size().x;
        p.galley(Pos2::new(right - w, line1 - g.size().y / 2.0), g, color);
        w + 10.0
    };
    let body = super::style::font_body(ui);
    let avail = (right - status_w - text_x).max(40.0);
    let name = job.name();
    let name_shown = super::widgets::middle_truncate(ui, &name, &body, avail * 0.5);
    let g = p.layout_no_wrap(name_shown, body, t.text_primary);
    let name_w = g.size().x;
    p.galley(
        Pos2::new(text_x, line1 - g.size().y / 2.0),
        g,
        t.text_primary,
    );
    let dest = job.destination();
    let data = super::style::font_data(ui);
    let dest_x = text_x + name_w + 10.0;
    let dest_w = text_x + avail - dest_x;
    if dest_w > 40.0 {
        let shown = super::widgets::middle_truncate(ui, &format!("→ {dest}"), &data, dest_w);
        p.text(
            Pos2::new(dest_x, line1),
            Align2::LEFT_CENTER,
            shown,
            data.clone(),
            t.text_muted,
        );
    }

    // Line 2: progress bar and figures, or the error.
    if let JobState::Failed(e) = &job.state {
        let shown = super::widgets::middle_truncate(ui, e, &meta, right - text_x);
        p.text(
            Pos2::new(text_x, line2),
            Align2::LEFT_CENTER,
            shown,
            meta,
            t.err,
        );
    } else {
        let bar_w = ((right - text_x) * 0.35).clamp(60.0, 180.0);
        let bar = Rect::from_min_size(Pos2::new(text_x, line2 - 1.5), Vec2::new(bar_w, 3.0));
        p.rect_filled(bar, radius::CONTROL, t.border_subtle);
        let frac = fraction(job);
        if frac > 0.0 {
            let fill = match job.state {
                JobState::Done => t.ok,
                JobState::Cancelled => t.text_muted,
                _ => t.accent,
            };
            p.rect_filled(
                Rect::from_min_size(bar.min, Vec2::new(bar_w * frac, 3.0)),
                radius::CONTROL,
                fill,
            );
        }
        let text_left = bar.right() + 8.0;
        let shown = super::widgets::middle_truncate(ui, &detail(job), &data, right - text_left);
        p.text(
            Pos2::new(text_left, line2),
            Align2::LEFT_CENTER,
            shown,
            data,
            t.text_muted,
        );
    }
    let tip_rect = Rect::from_min_max(rect.min, Pos2::new(right, rect.bottom()));
    if ui.rect_contains_pointer(tip_rect) {
        let tip = match &job.state {
            JobState::Failed(e) => format!("{dest}\n\n{e}"),
            _ => dest,
        };
        resp.on_hover_text(tip);
    }
}

/// The transfer list's header line: title, counts, Clear finished, Cancel
/// all. Returns true when the chevron was clicked.
pub fn header(
    ui: &mut Ui,
    q: &mut TransferQueue,
    ids: &[u64],
    t: &Tokens,
    open: Option<bool>,
) -> bool {
    let mut toggled = false;
    let (active, failed) = ids
        .iter()
        .filter_map(|id| q.jobs.iter().find(|j| j.id == *id))
        .fold((0, 0), |(a, f), j| {
            (
                a + j.state.is_active() as usize,
                f + matches!(j.state, JobState::Failed(_)) as usize,
            )
        });
    ui.horizontal(|ui| {
        ui.set_height(HEADER_H);
        ui.add_space(6.0);
        if let Some(open) = open {
            let chevron = if open {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            };
            if icons::icon_button(ui, t, chevron, "Show or hide the transfer list").clicked() {
                toggled = true;
            }
        }
        ui.label(super::widgets::header_text("Transfers", t));
        let mut parts = vec![format!("{active} active")];
        if failed > 0 {
            parts.push(format!("{failed} failed"));
        }
        ui.label(
            egui::RichText::new(parts.join(" · "))
                .small()
                .color(if failed > 0 { t.err } else { t.text_muted }),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(6.0);
            let finished = ids
                .iter()
                .filter_map(|id| q.jobs.iter().find(|j| j.id == *id))
                .any(|j| !j.state.is_active());
            if super::widgets::add_button_enabled(
                ui,
                finished,
                egui::Button::new("Clear finished").small(),
            )
            .clicked()
            {
                q.clear(ids);
            }
            if active > 0 && super::widgets::small_button(ui, "Cancel all").clicked() {
                for id in ids {
                    q.cancel(*id);
                }
            }
        });
    });
    toggled
}

/// The Transfers window: every transfer of every tab.
pub fn window(ctx: &egui::Context, app: &mut crate::app::RustermXApp) {
    if !app.view.show_transfers {
        return;
    }
    let t = app.chrome;
    let mut open = true;
    let mut actions = Vec::new();
    egui::Window::new("Transfers")
        .open(&mut open)
        .default_size([620.0, 320.0])
        .min_width(420.0)
        .min_height(160.0)
        .resizable(true)
        .collapsible(false)
        .show(ctx, |ui| {
            let ids: Vec<u64> = app.transfers.jobs.iter().map(|j| j.id).collect();
            header(ui, &mut app.transfers, &ids, &t, None);
            ui.separator();
            let ids: Vec<u64> = app.transfers.jobs.iter().map(|j| j.id).collect();
            if ids.is_empty() {
                ui.add_space(20.0);
                ui.vertical_centered(|ui| {
                    ui.label(
                        egui::RichText::new(
                            "No transfers. Drop files on a session's file panel, or use its \
                             Upload and Download buttons.",
                        )
                        .color(t.text_muted),
                    );
                });
                return;
            }
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    actions = rows(ui, &app.transfers, &ids, &t);
                });
        });
    if !open {
        app.view.show_transfers = false;
    }
    for a in apply(&mut app.transfers, actions) {
        if let Some(e) = run_local(&a) {
            app.toasts.push(crate::core::event::Level::Error, e);
        }
    }
    if app
        .transfers
        .jobs
        .iter()
        .any(|j| j.state == JobState::Running)
    {
        ctx.request_repaint_after(Duration::from_millis(250));
    }
}

/// Status bar text: "Transfers: idle", "Transfers: 2 active · 45%".
pub fn summary(q: &TransferQueue) -> String {
    let active: Vec<&Job> = q.jobs.iter().filter(|j| j.state.is_active()).collect();
    let failed = q
        .jobs
        .iter()
        .filter(|j| matches!(j.state, JobState::Failed(_)))
        .count();
    if active.is_empty() {
        return if failed > 0 {
            format!("Transfers: {failed} failed")
        } else {
            "Transfers: idle".into()
        };
    }
    let (done, total) = active.iter().fold((0u64, 0u64), |(d, t), j| {
        (
            d + j.progress.done.load(Ordering::Relaxed),
            t + j.progress.total.load(Ordering::Relaxed),
        )
    });
    let mut s = format!("Transfers: {} active", active.len());
    if let Some(pct) = (done * 100).checked_div(total) {
        s.push_str(&format!(" · {pct}%"));
    }
    if failed > 0 {
        s.push_str(&format!(" · {failed} failed"));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eta_reads_naturally() {
        assert_eq!(format_eta(Duration::from_millis(300)), "1 s");
        assert_eq!(format_eta(Duration::from_secs(59)), "59 s");
        assert_eq!(format_eta(Duration::from_secs(61)), "2 min");
        assert_eq!(format_eta(Duration::from_secs(3900)), "1 h 5 min");
    }

    #[test]
    fn summary_counts_active_and_failed() {
        let mut q = TransferQueue::new(None);
        assert_eq!(summary(&q), "Transfers: idle");
        let id = q.add(1, Direction::Download, "/tmp/a".into(), "/a".into(), false);
        assert_eq!(summary(&q), "Transfers: 1 active");
        q.jobs[0].progress.total.store(200, Ordering::Relaxed);
        q.jobs[0].progress.done.store(50, Ordering::Relaxed);
        assert_eq!(summary(&q), "Transfers: 1 active · 25%");
        q.jobs[0].state = JobState::Failed("x".into());
        assert_eq!(summary(&q), "Transfers: 1 failed");
        q.remove(id);
        assert_eq!(summary(&q), "Transfers: idle");
    }
}
