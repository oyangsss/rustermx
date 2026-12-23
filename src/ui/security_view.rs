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
    /// Unix time the window was locked (shown as "Locked at HH:MM").
    pub locked_at: Option<i64>,
    /// Wrong passwords in a row.
    pub failures: u32,
    /// No attempt is taken before this (after [`FREE_ATTEMPTS`] failures).
    pub retry_at: Option<Instant>,
    /// Whether the vault was open when the window was locked: it is opened
    /// again on unlock, otherwise the password is only checked.
    pub reopen_vault: bool,
    /// The title last sent to the window (locked or not).
    pub title_locked: Option<bool>,
}

/// Wrong passwords allowed before attempts are spaced out.
pub const FREE_ATTEMPTS: u32 = 5;

/// Wait before the next attempt after `failures` wrong passwords in a row:
/// none for the first [`FREE_ATTEMPTS`], then 5 s, 15 s and 30 s.
pub fn retry_delay(failures: u32) -> Option<Duration> {
    let extra = failures.checked_sub(FREE_ATTEMPTS)?;
    Some(Duration::from_secs(match extra {
        0 => 5,
        1 => 15,
        _ => 30,
    }))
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
    let busy = app.view.vault_busy;
    let modal = egui::Modal::new(Id::unique("vault_dialog"))
        .frame(widgets::dialog_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width(440.0);
            if busy {
                ui.disable();
            }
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
                            Ok(()) => {
                                *error = None;
                                let new = new.clone();
                                app.vault_work(
                                    move |v| v.create(&new),
                                    |app, r| app.vault_dialog_done(r, "Master password set"),
                                );
                            }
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
                            Ok(()) => {
                                *error = None;
                                let (old, new) = (old.clone(), new.clone());
                                app.vault_work(
                                    move |v| v.change_password(&old, &new),
                                    |app, r| app.vault_dialog_done(r, "Master password changed"),
                                );
                            }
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
                        Some(true) => {
                            *error = None;
                            let current = current.clone();
                            app.vault_work(
                                move |v| v.destroy(&current),
                                |app, r| {
                                    if r.is_ok() {
                                        app.forget_vault_marks();
                                        let sec = &mut app.settings.security;
                                        sec.lock_on_idle = false;
                                        if sec.credentials == CredentialStorage::Vault {
                                            sec.credentials = CredentialStorage::Never;
                                        }
                                        app.mark_settings_dirty();
                                    }
                                    app.vault_dialog_done(r, "Master password removed");
                                },
                            );
                        }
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
                        Some(true) => {
                            *error = None;
                            let password = password.clone();
                            app.vault_work(
                                move |v| v.unlock(&password),
                                |app, r| {
                                    let tabs = match (&r, &mut app.view.vault_dialog) {
                                        (Ok(()), Some(VaultDialog::Unlock { connect, .. })) => {
                                            std::mem::take(connect)
                                        }
                                        _ => Vec::new(),
                                    };
                                    app.vault_dialog_done(r, "");
                                    for tab in tabs {
                                        app.connect_tab_unchecked(tab);
                                    }
                                },
                            );
                        }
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
                        Some(true) => {
                            *error = None;
                            let (data, pass) = (data.clone(), passphrase.clone());
                            let file_name = file_name.clone();
                            app.vault_work(
                                move |_| exporter::open_export(&data, &pass),
                                move |app, r| match r {
                                    Ok(bundle) => {
                                        if app.view.vault_dialog.take().is_some() {
                                            app.open_import_preview(file_name, bundle);
                                        }
                                    }
                                    Err(exporter::ExportError::WrongPassphrase) => app
                                        .vault_dialog_error(
                                            "Wrong passphrase, or the file is damaged.".into(),
                                        ),
                                    Err(e) => app
                                        .vault_dialog_error(format!("Cannot open the backup: {e}")),
                                },
                            );
                        }
                        Some(false) => keep = false,
                        None => {}
                    }
                }
            }
        });
    if modal.should_close() && !busy {
        keep = false;
    }
    if keep && app.view.vault_dialog.is_none() {
        app.view.vault_dialog = Some(dialog);
    }
}

/// Full-window lock screen. Nothing of the workspace is drawn while it is up
/// (no terminal text, tab titles, session names or files exist in the frame),
/// and no input reaches a terminal. Connections and transfers keep running
/// underneath; their output is kept in the terminal buffers.
pub fn lock_screen(ctx: &egui::Context, app: &mut NexTermApp) {
    let chrome = app.chrome;
    // OS drops are refused while locked.
    ctx.input_mut(|i| {
        i.raw.dropped_files.clear();
        i.raw.hovered_files.clear();
    });
    let now = Instant::now();
    let waiting = app.view.lock.retry_at.filter(|t| *t > now);
    let checking = app.view.vault_busy;
    if let Some(t) = waiting {
        ctx.request_repaint_after((t - now).min(Duration::from_millis(250)));
    }
    egui::Area::new(Id::unique("lock_screen"))
        .order(egui::Order::Foreground)
        .fixed_pos(egui::Pos2::ZERO)
        .show(ctx, |ui| {
            let rect = ctx.content_rect();
            ui.painter().rect_filled(rect, 0.0, chrome.bg_app);
            // The window can still be moved by its empty top strip.
            if !app.settings.general.native_decorations {
                let strip = egui::Rect::from_min_max(
                    rect.min,
                    egui::pos2(rect.right(), rect.top() + super::tokens::size::TITLEBAR),
                );
                super::titlebar::drag_region(ui, strip, Id::unique("lock_drag"));
                let mut buttons = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(strip)
                        .layout(egui::Layout::right_to_left(egui::Align::Center)),
                );
                super::titlebar::window_buttons(&mut buttons, &chrome);
            }
            let width = 320.0;
            let area = egui::Rect::from_center_size(rect.center(), egui::vec2(width, 260.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
                ui.vertical_centered(|ui| {
                    widgets::logo(ui, 36.0, &chrome);
                    ui.add_space(10.0);
                    ui.label(RichText::new("NexTerm is locked").heading().strong());
                    let lock = &mut app.view.lock;
                    let when = lock
                        .locked_at
                        .map(|t| {
                            let clock = crate::utils::time::format_clock(t);
                            format!("Locked at {}", &clock[..clock.len().min(5)])
                        })
                        .unwrap_or_default();
                    ui.label(RichText::new(when).color(chrome.text_muted));
                    ui.label(
                        RichText::new("Your sessions and transfers are still running.")
                            .color(chrome.text_secondary),
                    );
                    ui.add_space(12.0);
                    let r = ui.add_enabled(
                        waiting.is_none() && !checking,
                        egui::TextEdit::singleline(&mut *lock.input)
                            .password(true)
                            .hint_text("Master password")
                            .desired_width(width),
                    );
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if !enter && waiting.is_none() && !checking {
                        r.request_focus();
                    }
                    let message = match waiting {
                        Some(t) => Some(format!(
                            "Too many wrong passwords. Try again in {} s.",
                            (t - now).as_secs() + 1
                        )),
                        None => lock.error.clone(),
                    };
                    if checking {
                        ui.add_space(4.0);
                        ui.label(RichText::new("Checking…").color(chrome.text_muted));
                    } else if let Some(e) = message {
                        ui.add_space(4.0);
                        ui.label(RichText::new(e).color(chrome.err));
                    }
                    ui.add_space(8.0);
                    let clicked = ui
                        .add_enabled_ui(waiting.is_none() && !checking, |ui| {
                            widgets::primary_button(ui, &chrome, "Unlock").clicked()
                        })
                        .inner;
                    if (enter || clicked)
                        && waiting.is_none()
                        && !checking
                        && !lock.input.is_empty()
                    {
                        app.try_unlock();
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
        self.forget_secrets(id, kinds);
    }

    /// Deletes these saved secrets of a session from the store.
    pub(crate) fn forget_secrets(&mut self, id: Uuid, kinds: Vec<SecretKind>) {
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

    /// Reads the secrets for an encrypted export (`"{id}/{kind}" → secret`
    /// for every selected session with saved secrets). The returned reader is
    /// slow and runs off the UI thread. Fails if the store is not usable
    /// (e.g. the vault is locked).
    pub fn export_secret_reader(
        &self,
        ids: &[Uuid],
    ) -> Result<
        impl FnOnce() -> Result<std::collections::BTreeMap<String, SecretString>, String> + Send,
        String,
    > {
        let wanted: Vec<(Uuid, SecretKind)> = ids
            .iter()
            .filter_map(|id| self.sessions.get(*id))
            .flat_map(|s| s.saved_secrets.iter().map(move |k| (s.id, *k)))
            .collect();
        let backend = self.credentials.backend(self.settings.security.credentials);
        if backend.is_none() && !wanted.is_empty() {
            return Err(
                "the credential store is not available (unlock the vault first)".to_string(),
            );
        }
        Ok(move || {
            let mut out = std::collections::BTreeMap::new();
            for (id, kind) in wanted {
                let acc = security::account(id, kind);
                match backend.as_ref().map(|b| b.get(&acc)) {
                    Some(Ok(Some(v))) => {
                        out.insert(acc, SecretString(v));
                    }
                    Some(Err(e)) => return Err(format!("reading saved secrets: {e}")),
                    _ => {}
                }
            }
            Ok(out)
        })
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
        self.in_background(
            move || {
                secrets
                    .into_iter()
                    .map(|(id, kind, value)| {
                        let r = backend.set(&security::account(id, kind), value.as_str());
                        if let Err(e) = &r {
                            tracing::warn!("storing an imported secret failed: {e}");
                        }
                        (id, kind, r.is_ok())
                    })
                    .collect::<Vec<_>>()
            },
            move |app, stored| {
                let mut ok = 0;
                for (id, kind, saved) in stored.unwrap_or_default() {
                    if saved {
                        app.sessions.set_secret_saved(id, kind, true);
                        ok += 1;
                    } else {
                        app.sessions.with_requires_input(id);
                    }
                }
                if ok < total {
                    app.toasts.push(
                        Level::Warning,
                        format!(
                            "{} of {total} saved password(s) could not be stored.",
                            total - ok
                        ),
                    );
                }
            },
        );
    }

    /// Records user activity and locks after the idle timeout, when the
    /// window is minimised, or when the OS session locks or sleeps (each if
    /// turned on in Settings › Security).
    pub fn check_idle_lock(&mut self, ctx: &egui::Context) {
        let sec = self.settings.security.clone();
        crate::utils::os_lock::sync(&mut self.os_lock, ctx, sec.lock_on_os_lock);
        let lock = &mut self.view.lock;
        let active = ctx.input(|i| !i.events.is_empty() || i.pointer.is_moving());
        let now = Instant::now();
        if active || lock.last_activity.is_none() {
            lock.last_activity = Some(now);
        }
        let os_locked = self.os_lock.as_ref().is_some_and(|w| w.take_trigger());
        if lock.locked || !self.credentials.vault.exists() {
            return;
        }
        if os_locked {
            self.lock_window();
            return;
        }
        if sec.lock_on_minimize && ctx.input(|i| i.viewport().minimized == Some(true)) {
            self.lock_window();
            return;
        }
        if !sec.lock_on_idle {
            return;
        }
        let timeout = Duration::from_secs(u64::from(sec.lock_timeout_minutes) * 60);
        let idle = now.duration_since(lock.last_activity.unwrap_or(now));
        if idle >= timeout {
            self.lock_window();
        } else {
            // Wake up once when the timeout is reached, not every frame.
            ctx.request_repaint_after(timeout - idle);
        }
    }

    /// The Lock command: locks at once, or, without a master password,
    /// offers to set one (the lock screen needs it).
    pub fn lock_now(&mut self) {
        if self.credentials.vault.exists() {
            self.lock_window();
        } else {
            self.notify(
                Level::Info,
                "Set a master password to lock NexTerm. Locking hides the window \
                 content until the password is entered again.",
            );
            self.view.vault_dialog = Some(VaultDialog::Create {
                new: Default::default(),
                confirm: Default::default(),
                error: None,
            });
        }
    }

    /// Locks the window: wipes the decrypted vault and the passwords typed
    /// during connections from memory. Connections stay up.
    pub fn lock_window(&mut self) {
        if self.view.lock.locked || !self.credentials.vault.exists() {
            return;
        }
        let reopen = self.credentials.vault.is_unlocked();
        self.credentials.vault.lock();
        for t in self.terminals.values() {
            if let Ok(mut c) = t.secrets.lock() {
                c.clear();
            }
        }
        self.view.prompt_inputs.clear();
        self.view.vault_dialog = None;
        self.view.paste_prompt = None;
        self.view.key_capture = Default::default();
        self.clipboard.cancel();
        self.view.hover_theme = None;
        self.view.hover_theme_next = None;
        self.view.hover_font = None;
        self.view.hover_font_next = None;
        let lock = &mut self.view.lock;
        lock.locked = true;
        lock.reopen_vault = reopen;
        lock.locked_at = Some(crate::utils::time::unix_now());
        lock.input = Secret::default();
        lock.error = None;
        self.egui_ctx.request_repaint();
        tracing::info!("window locked");
    }

    /// Closes the open vault dialog after its operation, or shows the error
    /// in it.
    fn vault_dialog_done(&mut self, r: Result<(), VaultError>, message: &str) {
        match r {
            Ok(()) => {
                self.view.vault_dialog = None;
                if self.view.lock.locked {
                    // Locked while the key was being derived.
                    self.credentials.vault.lock();
                }
                if !message.is_empty() {
                    self.toasts.push(Level::Success, message);
                }
            }
            Err(e) => self.vault_dialog_error(vault_error(e)),
        }
    }

    /// Checks the password typed on the lock screen (it is wiped right after)
    /// and unlocks, or counts a failure and spaces out further attempts.
    pub fn try_unlock(&mut self) {
        let typed = std::mem::take(&mut self.view.lock.input);
        let reopen = self.view.lock.reopen_vault;
        self.view.lock.error = None;
        self.vault_work(
            move |v| {
                if reopen {
                    v.unlock(&typed)
                } else {
                    v.verify(&typed)
                }
            },
            |app, r| app.unlock_checked(r),
        );
    }

    fn unlock_checked(&mut self, result: Result<(), VaultError>) {
        let lock = &mut self.view.lock;
        match result {
            Ok(()) => {
                lock.locked = false;
                lock.error = None;
                lock.failures = 0;
                lock.retry_at = None;
                lock.locked_at = None;
                lock.last_activity = Some(Instant::now());
                tracing::info!("window unlocked");
            }
            Err(VaultError::WrongPassword) => {
                lock.failures += 1;
                lock.retry_at = retry_delay(lock.failures).map(|d| Instant::now() + d);
                lock.error = Some(if lock.failures >= FREE_ATTEMPTS {
                    format!("Wrong master password ({} attempts).", lock.failures)
                } else {
                    "Wrong master password.".into()
                });
            }
            Err(e) => lock.error = Some(vault_error(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrong_passwords_are_spaced_out_after_five() {
        for n in 0..FREE_ATTEMPTS {
            assert_eq!(retry_delay(n), None);
        }
        let secs = |n| retry_delay(n).map(|d| d.as_secs());
        assert_eq!(secs(5), Some(5));
        assert_eq!(secs(6), Some(15));
        assert_eq!(secs(7), Some(30));
        assert_eq!(secs(40), Some(30));
    }
}
