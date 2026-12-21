//! Credential-storage UI: master-password dialogs, unlocking the vault, the
//! idle lock screen, opening an encrypted export, and the app-side handling
//! of saved secrets (applying connection updates, forgetting secrets of
//! deleted sessions, moving imported secrets into the store).
//!
//! Every password typed here lives in a `Zeroizing` buffer that is wiped
//! when the dialog closes.

use super::tokens::Tokens;
use super::widgets;
use crate::app::NexTermApp;
use crate::core::event::Level;
use crate::core::session::SecretKind;
use crate::core::settings::CredentialStorage;
use crate::security::vault::{VaultError, MIN_MASTER_LEN};
use crate::security::{self, CredentialUpdate, SecretString, StoreStatus};
use crate::session::exporter;
use eframe::egui::{self, Id, Key, RichText, Ui};
use std::time::{Duration, Instant};
use uuid::Uuid;
use zeroize::Zeroizing;

type Secret = Zeroizing<String>;

pub enum VaultDialog {
    /// Set the first master password (creates the vault).
    Create {
        new: Secret,
        confirm: Secret,
        error: Option<String>,
    },
    Change {
        old: Secret,
        new: Secret,
        confirm: Secret,
        error: Option<String>,
    },
    /// Remove the master password and every secret in the vault.
    Remove {
        current: Secret,
        error: Option<String>,
    },
    /// Unlock the vault; then connect these tabs.
    Unlock {
        password: Secret,
        error: Option<String>,
        connect: Vec<u64>,
    },
    /// Passphrase of an encrypted export being imported.
    DecryptImport {
        data: Vec<u8>,
        file_name: String,
        passphrase: Secret,
        error: Option<String>,
    },
}

/// Lock screen state.
#[derive(Default)]
pub struct LockState {
    pub locked: bool,
    pub input: Secret,
    pub error: Option<String>,
    pub last_activity: Option<Instant>,
}

fn password_field(ui: &mut Ui, label: &str, value: &mut Secret, focus: bool) -> bool {
    ui.label(label);
    let r = ui.add(
        egui::TextEdit::singleline(&mut **value)
            .password(true)
            .desired_width(f32::INFINITY),
    );
    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    if focus && !enter && ui.memory(|m| m.focused().is_none()) {
        r.request_focus();
    }
    ui.add_space(4.0);
    enter
}

fn error_line(ui: &mut Ui, chrome: &Tokens, error: &Option<String>) {
    if let Some(e) = error {
        ui.label(RichText::new(e).color(chrome.err));
    }
}

/// OK / Cancel row. `Some(true)` = OK.
fn buttons(ui: &mut Ui, chrome: &Tokens, ok: &str, enter: bool, danger: bool) -> Option<bool> {
    let mut r = None;
    ui.add_space(10.0);
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let b = if danger {
            widgets::danger_button(ui, chrome, ok)
        } else {
            widgets::primary_button(ui, chrome, ok)
        };
        if b.clicked() || enter {
            r = Some(true);
        }
        if widgets::secondary_button(ui, "Cancel").clicked() {
            r = Some(false);
        }
    });
    r
}

fn new_password_check(new: &str, confirm: &str) -> Result<(), String> {
    if new.chars().count() < MIN_MASTER_LEN {
        return Err(format!(
            "Use at least {MIN_MASTER_LEN} characters (a few words is easy to remember)."
        ));
    }
    if new != confirm {
        return Err("The two passwords do not match.".into());
    }
    Ok(())
}

fn vault_error(e: VaultError) -> String {
    match e {
        VaultError::WrongPassword => "Wrong master password.".into(),
        other => format!("{other}"),
    }
}

/// Shows the open vault dialog, if any.
pub fn show(ctx: &egui::Context, app: &mut NexTermApp) {
    let Some(mut dialog) = app.view.vault_dialog.take() else {
        return;
    };
    let chrome = app.chrome;
    let mut keep = true;
    let modal = egui::Modal::new(Id::unique("vault_dialog")).show(ctx, |ui| {
        ui.set_width(440.0);
        match &mut dialog {
            VaultDialog::Create {
                new,
                confirm,
                error,
            } => {
                ui.label(RichText::new("Set master password").heading().strong());
                ui.add_space(6.0);
                ui.label(
                    "The master password encrypts the NexTerm vault and unlocks the idle lock. \
                     It is not stored anywhere and cannot be recovered: if you forget it, the \
                     passwords saved in the vault are lost.",
                );
                ui.add_space(8.0);
                password_field(ui, "Master password", new, true);
                let enter = password_field(ui, "Repeat", confirm, false);
                error_line(ui, &chrome, error);
                match buttons(ui, &chrome, "Set password", enter, false) {
                    Some(true) => match new_password_check(new, confirm) {
                        Err(e) => *error = Some(e),
                        Ok(()) => match app.credentials.vault.create(new) {
                            Ok(()) => {
                                app.toasts.push(Level::Success, "Master password set");
                                keep = false;
                            }
                            Err(e) => *error = Some(vault_error(e)),
                        },
                    },
                    Some(false) => keep = false,
                    None => {}
                }
            }
            VaultDialog::Change {
                old,
                new,
                confirm,
                error,
            } => {
                ui.label(RichText::new("Change master password").heading().strong());
                ui.add_space(8.0);
                password_field(ui, "Current master password", old, true);
                password_field(ui, "New master password", new, false);
                let enter = password_field(ui, "Repeat new password", confirm, false);
                error_line(ui, &chrome, error);
                match buttons(ui, &chrome, "Change", enter, false) {
                    Some(true) => match new_password_check(new, confirm) {
                        Err(e) => *error = Some(e),
                        Ok(()) => match app.credentials.vault.change_password(old, new) {
                            Ok(()) => {
                                app.toasts.push(Level::Success, "Master password changed");
                                keep = false;
                            }
                            Err(e) => *error = Some(vault_error(e)),
                        },
                    },
                    Some(false) => keep = false,
                    None => {}
                }
            }
            VaultDialog::Remove { current, error } => {
                ui.label(RichText::new("Remove master password").heading().strong());
                ui.add_space(6.0);
                ui.label(
                    "This deletes the NexTerm vault with every password saved in it, and turns \
                     off the idle lock. Sessions will ask for their passwords again.",
                );
                ui.add_space(8.0);
                let enter = password_field(ui, "Current master password", current, true);
                error_line(ui, &chrome, error);
                match buttons(ui, &chrome, "Remove", enter, true) {
                    Some(true) => match app.credentials.vault.destroy(current) {
                        Ok(()) => {
                            app.forget_vault_marks();
                            app.settings.security.lock_on_idle = false;
                            if app.settings.security.credentials == CredentialStorage::Vault {
                                app.settings.security.credentials = CredentialStorage::Never;
                            }
                            app.mark_settings_dirty();
                            app.toasts.push(Level::Info, "Master password removed");
                            keep = false;
                        }
                        Err(e) => *error = Some(vault_error(e)),
                    },
                    Some(false) => keep = false,
                    None => {}
                }
            }
            VaultDialog::Unlock {
                password,
                error,
                connect,
            } => {
                ui.label(RichText::new("Unlock the vault").heading().strong());
                ui.add_space(6.0);
                ui.label("Enter the master password to use the passwords saved in the vault.");
                ui.add_space(8.0);
                let enter = password_field(ui, "Master password", password, true);
                error_line(ui, &chrome, error);
                match buttons(ui, &chrome, "Unlock", enter, false) {
                    Some(true) => match app.credentials.vault.unlock(password) {
                        Ok(()) => {
                            for tab in std::mem::take(connect) {
                                app.connect_tab_unchecked(tab);
                            }
                            keep = false;
                        }
                        Err(e) => *error = Some(vault_error(e)),
                    },
                    Some(false) => {
                        // Connect anyway: the user is asked for the password.
                        for tab in std::mem::take(connect) {
                            app.connect_tab_unchecked(tab);
                        }
                        keep = false;
                    }
                    None => {}
                }
            }
            VaultDialog::DecryptImport {
                data,
                file_name,
                passphrase,
                error,
            } => {
                ui.label(RichText::new("Encrypted backup").heading().strong());
                ui.add_space(6.0);
                ui.label(format!(
                    "“{file_name}” is encrypted. Enter the passphrase chosen when it was exported."
                ));
                ui.add_space(8.0);
                let enter = password_field(ui, "Passphrase", passphrase, true);
                error_line(ui, &chrome, error);
                match buttons(ui, &chrome, "Open", enter, false) {
                    Some(true) => match exporter::open_export(data, passphrase) {
                        Ok(bundle) => {
                            app.open_import_preview(file_name.clone(), bundle);
                            keep = false;
                        }
                        Err(exporter::ExportError::WrongPassphrase) => {
                            *error = Some("Wrong passphrase, or the file is damaged.".into())
                        }
                        Err(e) => *error = Some(format!("Cannot open the backup: {e}")),
                    },
                    Some(false) => keep = false,
                    None => {}
                }
            }
        }
    });
    if modal.should_close() {
        keep = false;
    }
    if keep && app.view.vault_dialog.is_none() {
        app.view.vault_dialog = Some(dialog);
    }
}

/// Full-window lock screen shown after the idle timeout. Connections keep
/// running underneath; only the window content is hidden.
pub fn lock_screen(ctx: &egui::Context, app: &mut NexTermApp) {
    let chrome = app.chrome;
    egui::Area::new(Id::unique("lock_screen"))
        .order(egui::Order::Foreground)
        .fixed_pos(egui::Pos2::ZERO)
        .show(ctx, |ui| {
            let rect = ctx.content_rect();
            ui.painter().rect_filled(rect, 0.0, chrome.bg_app);
            ui.allocate_rect(rect, egui::Sense::click_and_drag());
            let width = 340.0;
            let area = egui::Rect::from_center_size(rect.center(), egui::vec2(width, 230.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
                ui.vertical_centered(|ui| {
                    widgets::logo(ui, 44.0, &chrome);
                    ui.add_space(8.0);
                    ui.label(RichText::new("NexTerm is locked").heading().strong());
                    ui.label(
                        RichText::new("Your sessions are still connected.")
                            .color(chrome.text_secondary),
                    );
                    ui.add_space(10.0);
                    let lock = &mut app.view.lock;
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut *lock.input)
                            .password(true)
                            .hint_text("Master password")
                            .desired_width(width),
                    );
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if !enter {
                        r.request_focus();
                    }
                    if let Some(e) = &lock.error {
                        ui.label(RichText::new(e).color(chrome.err));
                    }
                    ui.add_space(6.0);
                    let clicked = widgets::primary_button(ui, &chrome, "Unlock").clicked();
                    if enter || clicked {
                        let typed = std::mem::take(&mut lock.input);
                        match app.credentials.vault.unlock(&typed) {
                            Ok(()) => {
                                let lock = &mut app.view.lock;
                                lock.locked = false;
                                lock.error = None;
                                lock.last_activity = Some(Instant::now());
                            }
                            Err(e) => app.view.lock.error = Some(vault_error(e)),
                        }
                    }
                });
            });
        });
}

impl NexTermApp {
    /// Status line for the Settings page and prompts.
    pub fn credential_status(&self) -> StoreStatus {
        self.credentials.status(self.settings.security.credentials)
    }

    /// Applies "saved / removed" reports from connections to the sessions.
    pub fn apply_credential_updates(&mut self, updates: Vec<CredentialUpdate>) {
        for u in updates {
            if let Some(e) = &u.error {
                self.toasts.push(
                    Level::Warning,
                    format!(
                        "Could not update the saved {}: {e}",
                        u.kind.label().to_lowercase()
                    ),
                );
            }
            let was = self
                .sessions
                .get(u.session)
                .is_some_and(|s| s.saved_secrets.contains(&u.kind));
            if was != u.saved {
                self.sessions.set_secret_saved(u.session, u.kind, u.saved);
                if u.saved && u.error.is_none() {
                    let store = match self.credential_status() {
                        StoreStatus::Ready(n) => n,
                        _ => "the credential store",
                    };
                    self.toasts.push(
                        Level::Success,
                        format!("{} saved in {store}", u.kind.label()),
                    );
                }
            }
        }
    }

    /// Deletes every saved secret of a session from the store (session
    /// deleted, or "Forget saved passwords" in the editor).
    pub fn forget_session_secrets(&mut self, id: Uuid) {
        let Some(kinds) = self
            .sessions
            .get(id)
            .map(|s| s.saved_secrets.iter().copied().collect::<Vec<_>>())
        else {
            return;
        };
        if kinds.is_empty() {
            return;
        }
        match self.credentials.backend(self.settings.security.credentials) {
            Some(b) => security::forget_session(b, id, kinds.clone()),
            None => tracing::warn!(
                "credential store not available: saved secrets of a deleted session were left in it"
            ),
        }
        for k in kinds {
            self.sessions.set_secret_saved(id, k, false);
        }
    }

    /// The vault was deleted: no session has secrets in it any more.
    pub fn forget_vault_marks(&mut self) {
        if self.settings.security.credentials != CredentialStorage::Vault {
            return;
        }
        let ids: Vec<(Uuid, Vec<SecretKind>)> = self
            .sessions
            .all()
            .iter()
            .filter(|s| !s.saved_secrets.is_empty())
            .map(|s| (s.id, s.saved_secrets.iter().copied().collect()))
            .collect();
        for (id, kinds) in ids {
            for k in kinds {
                self.sessions.set_secret_saved(id, k, false);
            }
        }
    }

    /// Does connecting session `id` (or its jump hosts) need the vault to be
    /// unlocked first?
    pub fn needs_vault_unlock(&self, id: Uuid) -> bool {
        if self.settings.security.credentials != CredentialStorage::Vault
            || self.credential_status() != StoreStatus::Locked
        {
            return false;
        }
        self.resolve_chain(id)
            .map(|chain| chain.iter().any(|s| !s.saved_secrets.is_empty()))
            .unwrap_or(false)
    }

    /// Opens (or extends) the unlock dialog for a connection.
    pub fn request_unlock_for(&mut self, tab_id: u64) {
        match &mut self.view.vault_dialog {
            Some(VaultDialog::Unlock { connect, .. }) => {
                if !connect.contains(&tab_id) {
                    connect.push(tab_id);
                }
            }
            Some(_) => {}
            None => {
                self.view.vault_dialog = Some(VaultDialog::Unlock {
                    password: Secret::default(),
                    error: None,
                    connect: vec![tab_id],
                })
            }
        }
    }

    /// Secrets read for an encrypted export: `"{id}/{kind}" → secret` for
    /// every selected session with saved secrets. Fails if the store is not
    /// usable (e.g. the vault is locked).
    pub fn collect_export_secrets(
        &self,
        ids: &[Uuid],
    ) -> Result<std::collections::BTreeMap<String, SecretString>, String> {
        let mut out = std::collections::BTreeMap::new();
        let wanted: Vec<(Uuid, SecretKind)> = ids
            .iter()
            .filter_map(|id| self.sessions.get(*id))
            .flat_map(|s| s.saved_secrets.iter().map(move |k| (s.id, *k)))
            .collect();
        if wanted.is_empty() {
            return Ok(out);
        }
        let backend = self
            .credentials
            .backend(self.settings.security.credentials)
            .ok_or("the credential store is not available (unlock the vault first)")?;
        for (id, kind) in wanted {
            let acc = security::account(id, kind);
            match backend.get(&acc) {
                Ok(Some(v)) => {
                    out.insert(acc, SecretString(v));
                }
                Ok(None) => {}
                Err(e) => return Err(format!("reading saved secrets: {e}")),
            }
        }
        Ok(out)
    }

    /// Moves secrets from an imported encrypted backup into the store.
    pub fn store_imported_secrets(&mut self, secrets: Vec<(Uuid, SecretKind, SecretString)>) {
        if secrets.is_empty() {
            return;
        }
        let total = secrets.len();
        let Some(backend) = self.credentials.backend(self.settings.security.credentials) else {
            for (id, _, _) in &secrets {
                self.sessions.with_requires_input(*id);
            }
            self.toasts.push(
                Level::Warning,
                format!(
                    "{total} saved password(s) in the backup were not imported: no credential \
                     store is available (Settings › Security). You will be asked for them."
                ),
            );
            return;
        };
        let mut failed = 0;
        for (id, kind, value) in secrets {
            match backend.set(&security::account(id, kind), value.as_str()) {
                Ok(()) => {
                    self.sessions.set_secret_saved(id, kind, true);
                }
                Err(e) => {
                    tracing::warn!("storing an imported secret failed: {e}");
                    self.sessions.with_requires_input(id);
                    failed += 1;
                }
            }
        }
        if failed > 0 {
            self.toasts.push(
                Level::Warning,
                format!("{failed} of {total} saved password(s) could not be stored."),
            );
        }
    }

    /// Records user activity and locks after the idle timeout.
    pub fn check_idle_lock(&mut self, ctx: &egui::Context) {
        let sec = &self.settings.security;
        let lock = &mut self.view.lock;
        let active = ctx.input(|i| !i.events.is_empty() || i.pointer.is_moving());
        let now = Instant::now();
        if active || lock.last_activity.is_none() {
            lock.last_activity = Some(now);
        }
        if lock.locked || !sec.lock_on_idle || !self.credentials.vault.exists() {
            return;
        }
        let timeout = Duration::from_secs(u64::from(sec.lock_timeout_minutes) * 60);
        let idle = now.duration_since(lock.last_activity.unwrap_or(now));
        if idle >= timeout {
            self.lock_now();
        } else {
            // Wake up once when the timeout is reached, not every frame.
            ctx.request_repaint_after(timeout - idle);
        }
    }

    /// Locks the window and the vault.
    pub fn lock_now(&mut self) {
        if !self.credentials.vault.exists() {
            return;
        }
        self.credentials.vault.lock();
        self.view.prompt_inputs.clear();
        self.view.vault_dialog = None;
        let lock = &mut self.view.lock;
        lock.locked = true;
        lock.input = Secret::default();
        lock.error = None;
    }
}
