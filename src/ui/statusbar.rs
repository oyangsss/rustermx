//! Bottom status bar (24 px, 11 px muted text). Left: connection state and
//! host. Right: encoding, transfers, version. Colour appears only for an
//! error.

use super::actions::Action;
use super::icons::{self, Icon};
use super::tokens::{size, Status};
use crate::app::RustermXApp;
use crate::core::workspace::TabKind;
use crate::terminal::session::ConnState;
use crate::utils::process_stats::format_bytes;
use eframe::egui::{self, Align, Layout, RichText, Stroke};
use std::time::Duration;

pub fn show(ui: &mut egui::Ui, app: &mut RustermXApp, modal: bool) {
    let t = app.chrome;
    if app.settings.appearance.show_memory_in_status
        && app.stats.refresh_every(Duration::from_secs(2))
    {
        ui.ctx().request_repaint_after(Duration::from_secs(2));
    }
    egui::Panel::bottom("status_bar")
        .exact_size(size::STATUS)
        .frame(
            egui::Frame::NONE
                .fill(t.bg_app)
                .stroke(Stroke::new(1.0, t.border_subtle))
                .inner_margin(egui::Margin::symmetric(10, 0)),
        )
        .show(ui, |ui| {
            if modal {
                ui.disable();
            }
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                let small = |s: String| RichText::new(s).small().color(t.text_muted);
                let mono = |s: String| {
                    RichText::new(s)
                        .small()
                        .family(egui::FontFamily::Monospace)
                        .color(t.text_muted)
                };
                let active = app.workspace.active().cloned();
                let status = active
                    .as_ref()
                    .map(|tab| app.tab_status(tab.id))
                    .unwrap_or(Status::Idle);
                let state_text = active
                    .as_ref()
                    .and_then(|tab| app.terminals.get(&tab.id))
                    .map(|term| match &term.state {
                        ConnState::Connecting(step) => step.clone(),
                        ConnState::Connected => "Connected".to_string(),
                        ConnState::Closed { error: None } => "Disconnected".into(),
                        ConnState::Closed { error: Some(_) } => "Connection failed".into(),
                    });
                let error = status == Status::Error;
                let state_label = |ui: &mut egui::Ui, text: String| {
                    if error {
                        icons::show(ui, Icon::Alert, t.err);
                        ui.label(RichText::new(text).small().color(t.err));
                    } else {
                        ui.label(small(text));
                    }
                };
                match active.as_ref().map(|tab| &tab.kind) {
                    Some(TabKind::LocalShell) => {
                        state_label(ui, state_text.unwrap_or_else(|| "Not started".into()));
                        ui.label(small("Local shell".into()));
                    }
                    Some(TabKind::Session(id)) => match app.sessions.get(*id) {
                        Some(s) => {
                            state_label(ui, state_text.unwrap_or_else(|| "Not connected".into()));
                            if s.protocol.needs_host() {
                                ui.add(egui::Label::new(mono(s.endpoint())).truncate());
                            }
                            ui.label(small(s.protocol.short().into()));
                        }
                        None => {
                            ui.label(small("Session no longer exists".into()));
                        }
                    },
                    _ => {
                        ui.label(small("Ready".into()));
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(small(format!("RustermX {}", crate::APP_VERSION)));
                    if app.credentials.vault.exists() {
                        let sec = &app.settings.security;
                        let auto = if sec.lock_on_idle {
                            format!("Locks after {} min idle", sec.lock_timeout_minutes)
                        } else {
                            "No automatic lock".to_string()
                        };
                        let r = ui
                            .add(egui::Label::new(small("Lock".into())).sense(egui::Sense::click()))
                            .on_hover_text(format!(
                                "{} · {auto}",
                                super::keys::shown("Lock now (Ctrl+Shift+L)")
                            ));
                        if r.clicked() {
                            app.actions.push(Action::LockNow);
                        }
                    }
                    if app.settings.appearance.show_memory_in_status {
                        let mem = app
                            .stats
                            .rss_bytes
                            .map(format_bytes)
                            .unwrap_or_else(|| "n/a".into());
                        if ui
                            .add(
                                egui::Label::new(small(format!("RAM {mem}")))
                                    .sense(egui::Sense::click()),
                            )
                            .on_hover_text("Open diagnostics")
                            .clicked()
                        {
                            app.actions.push(Action::ToggleDiagnostics);
                        }
                    }
                    let summary = super::transfers_view::summary(&app.transfers);
                    let failed = summary.contains("failed");
                    let text = if failed {
                        small(summary).color(app.chrome.err)
                    } else {
                        small(summary)
                    };
                    if ui
                        .add(egui::Label::new(text).sense(egui::Sense::click()))
                        .on_hover_text("Show transfers")
                        .clicked()
                    {
                        app.view.show_transfers = !app.view.show_transfers;
                    }
                    let edits = &app.edits.items;
                    if !edits.is_empty() {
                        use crate::sftp::edit::EditState;
                        let trouble = edits
                            .iter()
                            .any(|e| matches!(e.state, EditState::Conflict | EditState::Failed(_)));
                        let mut text = small(format!("Editing {}", edits.len()));
                        if trouble {
                            text = text.color(app.chrome.err);
                        }
                        if ui
                            .add(egui::Label::new(text).sense(egui::Sense::click()))
                            .on_hover_text("Server files open in your editor")
                            .clicked()
                        {
                            app.view.show_edits = !app.view.show_edits;
                        }
                    }
                    ui.label(small(app.settings.terminal.encoding.clone()));
                    let open = app.open_connection_count();
                    if open > 0 {
                        ui.label(small(format!("{open} open")))
                            .on_hover_text("Open connections");
                    }
                });
            });
        });
}
