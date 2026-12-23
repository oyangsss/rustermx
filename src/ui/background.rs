//! Work that must not hold up a frame, and what happens with its result:
//! file dialogs, exports, password checks. The work runs on its own thread
//! ([`Task`]); its continuation runs on the UI thread in a later frame.

use super::security_view::VaultDialog;
use crate::app::RustermXApp;
use crate::core::event::Level;
use crate::utils::task::{Poll, Task};
use eframe::egui;
use std::path::PathBuf;

/// Checks a task; `None` once it is finished and its continuation has run.
type Pending = Box<dyn FnOnce(&mut RustermXApp) -> Option<Pending2>>;
/// (A boxed closure cannot name its own type, hence the wrapper.)
pub struct Pending2(Pending);

#[derive(Default)]
pub struct Background {
    jobs: Vec<Pending2>,
    /// A file dialog is open (only one at a time).
    picking: bool,
}

/// A path setting filled in from a file dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathTarget {
    /// Program for editing files of the server.
    Editor,
    /// Private key of the session being edited.
    PrivateKey,
    /// Local folder of the session being edited.
    SessionLocalDir,
    DownloadDir,
    SftpLocalDir,
    TerminalFont,
}

fn step<T: Send + 'static>(
    task: Task<T>,
    then: impl FnOnce(&mut RustermXApp, Option<T>) + 'static,
) -> Pending {
    Box::new(move |app| match task.poll() {
        Poll::Running => Some(Pending2(step(task, then))),
        Poll::Done(v) => {
            then(app, Some(v));
            None
        }
        Poll::Lost => {
            then(app, None);
            None
        }
    })
}

impl RustermXApp {
    /// Runs `work` on its own thread and then `then` on the UI thread
    /// (with `None` if the work failed to finish).
    pub fn in_background<T: Send + 'static>(
        &mut self,
        work: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(&mut RustermXApp, Option<T>) + 'static,
    ) {
        let task = Task::spawn(&self.egui_ctx, work);
        self.view.background.jobs.push(Pending2(step(task, then)));
    }

    /// Shows a file dialog without stopping the window: `ask` runs the
    /// dialog, `then` gets the chosen path (not called on cancel).
    pub fn pick_path(
        &mut self,
        ask: impl FnOnce(rfd::FileDialog) -> Option<PathBuf> + Send + 'static,
        then: impl FnOnce(&mut RustermXApp, PathBuf) + 'static,
    ) {
        if self.view.background.picking {
            self.notify(Level::Info, "A file dialog is already open.");
            return;
        }
        self.view.background.picking = true;
        self.in_background(
            move || ask(rfd::FileDialog::new()),
            |app, path| {
                app.view.background.picking = false;
                if let Some(p) = path.flatten() {
                    then(app, p);
                }
            },
        );
    }

    /// Runs the continuations of finished work. Not while locked: they may
    /// open dialogs.
    pub fn poll_background(&mut self) {
        for job in std::mem::take(&mut self.view.background.jobs) {
            if let Some(rest) = (job.0)(self) {
                self.view.background.jobs.push(rest);
            }
        }
    }

    /// "Choose…" buttons in the settings and the session editor.
    pub fn choose_path(&mut self, target: PathTarget) {
        self.pick_path(
            move |d| match target {
                PathTarget::PrivateKey => d.set_title("Select private key").pick_file(),
                PathTarget::Editor => d.set_title("Text editor").pick_file(),
                PathTarget::TerminalFont => d
                    .set_title("Terminal font")
                    .add_filter("Fonts", &["ttf", "otf", "ttc"])
                    .pick_file(),
                _ => d.pick_folder(),
            },
            move |app, path| match target {
                PathTarget::PrivateKey => {
                    if let Some(s) = app.edited_session() {
                        s.private_key_path = Some(path);
                    }
                }
                PathTarget::SessionLocalDir => {
                    if let Some(s) = app.edited_session() {
                        s.local_directory = Some(path);
                    }
                }
                PathTarget::Editor => {
                    app.settings.sftp.editor = Some(path);
                    app.mark_settings_dirty();
                }
                PathTarget::DownloadDir => {
                    app.settings.general.default_download_dir = Some(path);
                    app.mark_settings_dirty();
                }
                PathTarget::SftpLocalDir => {
                    app.settings.sftp.default_local_dir = Some(path);
                    app.mark_settings_dirty();
                }
                PathTarget::TerminalFont => {
                    app.actions.push(super::actions::Action::SetGlobalFont(
                        path.to_string_lossy().into_owned(),
                    ));
                }
            },
        );
    }

    /// Runs a master-password operation off the UI thread (key derivation
    /// is slow on purpose) and tells the open dialog about the result.
    pub(crate) fn vault_work<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&crate::security::vault::Vault) -> T + Send + 'static,
        then: impl FnOnce(&mut RustermXApp, T) + 'static,
    ) {
        let vault = self.credentials.vault.clone();
        self.view.vault_busy = true;
        let task = Task::spawn(&self.egui_ctx, move || work(&vault));
        let then = move |app: &mut RustermXApp, r: Option<T>| {
            app.view.vault_busy = false;
            match r {
                Some(r) => then(app, r),
                None => app.vault_dialog_error("The operation did not finish.".into()),
            }
        };
        self.view.vault_jobs.jobs.push(Pending2(step(task, then)));
    }

    /// Continuations of [`Self::vault_work`]; these also run while locked
    /// (unlocking is one of them).
    pub(crate) fn poll_vault_work(&mut self) {
        for job in std::mem::take(&mut self.view.vault_jobs.jobs) {
            if let Some(rest) = (job.0)(self) {
                self.view.vault_jobs.jobs.push(rest);
            }
        }
    }

    pub(crate) fn vault_dialog_error(&mut self, message: String) {
        match &mut self.view.vault_dialog {
            Some(
                VaultDialog::Create { error, .. }
                | VaultDialog::Change { error, .. }
                | VaultDialog::Remove { error, .. }
                | VaultDialog::Unlock { error, .. }
                | VaultDialog::DecryptImport { error, .. },
            ) => *error = Some(message),
            None if self.view.lock.locked => self.view.lock.error = Some(message),
            None => {}
        }
    }
}

/// A quiet "Checking…" line with a spinner.
pub fn busy_line(ui: &mut egui::Ui, text: &str) {
    ui.horizontal(|ui| {
        ui.add(egui::Spinner::new().size(14.0));
        ui.label(egui::RichText::new(text).weak());
    });
}
