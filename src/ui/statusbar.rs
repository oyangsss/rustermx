//! Bottom status bar.

use super::actions::Action;
use crate::app::NexTermApp;
use crate::core::workspace::TabKind;
use crate::utils::process_stats::format_bytes;
use eframe::egui::{self, Align, Layout, RichText};
use std::time::Duration;

pub fn show(ui: &mut egui::Ui, app: &mut NexTermApp, modal: bool) {
    let chrome = app.chrome;
    if app.settings.appearance.show_memory_in_status
        && app.stats.refresh_every(Duration::from_secs(2))
    {
        ui.ctx().request_repaint_after(Duration::from_secs(2));
    }
    egui::Panel::bottom("status_bar")
        .exact_size(24.0)
        .frame(
            egui::Frame::NONE
                .fill(chrome.status_bg)
                .inner_margin(egui::Margin::symmetric(10, 2)),
        )
        .show(ui, |ui| {
            if modal {
                ui.disable();
            }
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                let small = |t: String| RichText::new(t).size(11.5).color(chrome.text_dim);
                let active = app.workspace.active().cloned();
                let term = active.as_ref().and_then(|t| app.terminals.get(&t.id));
                let (dot, state_text) = match term {
                    Some(t) => super::session_tab::state_style(&chrome, &t.state),
                    None => (chrome.text_dim, "Not connected".to_string()),
                };
                match active.as_ref().map(|t| &t.kind) {
                    Some(TabKind::LocalShell) => {
                        ui.label(RichText::new("⏺").size(11.0).color(dot));
                        ui.label(small(state_text));
                        ui.label(small("Local shell".into()));
                    }
                    Some(TabKind::Session(id)) => match app.sessions.get(*id) {
                        Some(s) => {
                            ui.label(RichText::new("⏺").size(11.0).color(dot));
                            ui.add(egui::Label::new(small(state_text)).truncate());
                            if s.protocol.needs_host() {
                                ui.label(small(format!("Host: {}", s.host)));
                                if !s.username.is_empty() {
                                    ui.label(small(format!("User: {}", s.username)));
                                }
                            }
                            ui.label(small(s.protocol.short().into()));
                        }
                        None => {
                            ui.label(small("Session no longer exists".into()));
                        }
                    },
                    _ => {
                        ui.label(RichText::new("⏺").size(11.0).color(chrome.success));
                        ui.label(small("Ready".into()));
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(small(format!("v{}", crate::APP_VERSION)));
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
                    ui.label(small(app.settings.terminal.encoding.clone()));
                    ui.label(small(super::file_manager::transfer_summary(&app.transfers)));
                    let open = app.open_connection_count();
                    if open > 0 {
                        ui.label(small(format!("{open} open connection(s)")));
                    }
                    ui.label(small(format!("{} saved sessions", app.sessions.len())));
                });
            });
        });
}
