//! The "Edited files" window: server files open in a local editor.

use super::icons::{self, Icon};
use super::widgets;
use crate::app::RustermXApp;
use crate::core::event::Level;
use crate::sftp::edit::{EditEvent, EditState};
use crate::sftp::transfer::Access;
use crate::terminal::session::ConnState;
use crate::ui::toasts::ToastAction;
use eframe::egui::{self, RichText};
use std::path::Path;

impl RustermXApp {
    /// The file access of a tab, for work that can wait for it.
    pub(crate) fn file_access(
        terminals: &std::collections::HashMap<u64, crate::terminal::session::TerminalSession>,
        tab: u64,
    ) -> Access {
        let Some(t) = terminals.get(&tab) else {
            return Access::Gone;
        };
        match &t.sftp {
            Some(r) => Access::Ready(r.clone()),
            None if t.sftp_pending || matches!(t.state, ConnState::Connecting(_)) => Access::Soon,
            None => Access::Gone,
        }
    }

    /// Opens a file of the server in the local editor.
    pub fn edit_remote(&mut self, tab: u64, path: &str) {
        let Some(remote) = self.terminals.get(&tab).and_then(|t| t.sftp.clone()) else {
            self.notify(Level::Warning, "Not connected.");
            return;
        };
        let rt = crate::ssh::runtime().handle();
        if let Some(EditEvent::Open(p)) = self.edits.open(tab, path, &remote, rt) {
            self.open_in_editor(&p);
        }
    }

    fn open_in_editor(&mut self, path: &Path) {
        let editor = self.settings.sftp.editor.clone();
        if let Err(e) = crate::utils::reveal::edit(path, editor.as_deref()) {
            self.notify(
                Level::Error,
                format!("The editor could not be started (Settings › SFTP): {e}"),
            );
        }
    }

    /// Sends saved files and tells about it. Runs every frame.
    pub fn poll_edits(&mut self) {
        for tab in self.edits.items.iter().map(|e| e.tab_id) {
            // After a reconnect with the file panel closed.
            if let Some(t) = self.terminals.get_mut(&tab) {
                if t.state == ConnState::Connected && t.sftp_error.is_none() {
                    t.request_sftp();
                }
            }
        }
        let terminals = &self.terminals;
        let rt = crate::ssh::runtime().handle();
        let events = self.edits.poll(rt, |tab| Self::file_access(terminals, tab));
        for ev in events {
            match ev {
                EditEvent::Open(p) => self.open_in_editor(&p),
                EditEvent::Uploaded { tab_id, name } => {
                    self.notify(Level::Success, format!("“{name}” saved on the server"));
                    let sftp = self.terminals.get(&tab_id).and_then(|t| t.sftp.clone());
                    if let Some(fm) = self.file_managers.get_mut(&tab_id) {
                        fm.transfer_finished(crate::sftp::transfer::Direction::Upload, &sftp);
                    }
                }
                EditEvent::Conflict { name } => {
                    self.view.show_edits = true;
                    self.notify(
                        Level::Warning,
                        format!(
                            "“{name}” was changed on the server by someone else. \
                             Your version was not sent."
                        ),
                    );
                }
                EditEvent::Failed { name, error } => {
                    self.notify(Level::Error, format!("“{name}”: {error}"));
                }
            }
        }
    }

    /// Stops watching files; tells where unsent changes are.
    pub(crate) fn stop_edits(&mut self, ids: Vec<u64>) {
        for id in ids {
            if let Some(p) = self.edits.stop(id) {
                self.toasts.push_with(
                    Level::Warning,
                    "Your changes were not sent to the server; they are kept in",
                    Some(p.display().to_string()),
                    vec![ToastAction::ShowInFolder(p)],
                );
            }
        }
    }
}

enum Do {
    Open(std::path::PathBuf),
    Overwrite(u64),
    Retry(u64),
    Stop(u64),
}

pub fn window(ctx: &egui::Context, app: &mut RustermXApp) {
    if !app.view.show_edits {
        return;
    }
    let t = app.chrome;
    let mut open = true;
    let mut todo = None;
    egui::Window::new("Edited files")
        .open(&mut open)
        .default_size([560.0, 220.0])
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center())
        .min_width(420.0)
        .resizable(true)
        .collapsible(false)
        .show(ctx, |ui| {
            if app.edits.items.is_empty() {
                ui.label(
                    RichText::new(
                        "No files are being edited. Right-click a file on the server and \
                         choose Edit.",
                    )
                    .color(t.text_muted),
                );
                return;
            }
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for e in &app.edits.items {
                        ui.horizontal(|ui| {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if icons::icon_button(ui, &t, Icon::Close, "Stop editing")
                                        .clicked()
                                    {
                                        todo = Some(Do::Stop(e.id));
                                    }
                                    if e.state != EditState::Opening
                                        && icons::icon_button(
                                            ui,
                                            &t,
                                            Icon::Pencil,
                                            "Open in the editor again",
                                        )
                                        .clicked()
                                    {
                                        todo = Some(Do::Open(e.local.clone()));
                                    }
                                    ui.with_layout(
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            ui.add(egui::Label::new(e.name()).truncate())
                                                .on_hover_text(&e.remote);
                                        },
                                    );
                                },
                            );
                        });
                        let (text, color) = match &e.state {
                            EditState::Opening => ("Fetching…".to_string(), t.text_muted),
                            EditState::Synced if e.saves == 0 => {
                                ("Saving it sends it to the server".into(), t.text_muted)
                            }
                            EditState::Synced => {
                                (format!("Saved on the server ({}×)", e.saves), t.ok)
                            }
                            EditState::Uploading => ("Sending…".into(), t.text_secondary),
                            EditState::Conflict => {
                                ("Changed on the server since you opened it".into(), t.warn)
                            }
                            EditState::Failed(e) => (format!("Not sent: {e}"), t.err),
                        };
                        ui.label(RichText::new(text).small().color(color));
                        ui.horizontal(|ui| match e.state {
                            EditState::Conflict => {
                                if widgets::button(ui, "Overwrite the server's version").clicked() {
                                    todo = Some(Do::Overwrite(e.id));
                                }
                                ui.label(
                                    RichText::new("or stop editing: your version stays on disk")
                                        .small()
                                        .color(t.text_muted),
                                );
                            }
                            EditState::Failed(_) if widgets::button(ui, "Try again").clicked() => {
                                todo = Some(Do::Retry(e.id));
                            }
                            _ => {}
                        });
                        ui.separator();
                    }
                });
        });
    app.view.show_edits &= open;
    match todo {
        Some(Do::Open(p)) => app.open_in_editor(&p),
        Some(Do::Overwrite(id)) => app.edits.overwrite(id),
        Some(Do::Retry(id)) => app.edits.retry(id),
        Some(Do::Stop(id)) => app.stop_edits(vec![id]),
        None => {}
    }
}
