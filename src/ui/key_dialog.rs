//! Creating an SSH key, and setting up login with one on a connected server.

use super::tokens::Tokens;
use super::{style, widgets};
use crate::app::RustermXApp;
use crate::core::event::Level;
use crate::core::session::{AuthMethod, SecretKind};
use crate::sftp::Remote;
use crate::ssh::keys::{self, LocalKey};
use eframe::egui::{self, Id, RichText};
use std::path::PathBuf;
use uuid::Uuid;
use zeroize::Zeroizing;

/// What the key is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// Just a new key.
    Create,
    /// A new key for the session being edited.
    ForEditor,
    /// Log in to the connected session of this tab with a key.
    Install { tab: u64, session: Uuid },
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Step {
    Form,
    /// The key is being created.
    Creating,
    /// Waiting for SFTP on the tab's connection.
    Opening,
    /// The key is being added on the server.
    Sending,
    Done,
}

pub struct KeyDialog {
    purpose: Purpose,
    found: Vec<LocalKey>,
    /// Index into `found`; `None` makes a new key.
    chosen: Option<usize>,
    path: String,
    comment: String,
    passphrase: Zeroizing<String>,
    repeat: Zeroizing<String>,
    step: Step,
    key: Option<LocalKey>,
    error: Option<String>,
}

impl KeyDialog {
    pub fn new(purpose: Purpose) -> Self {
        let dir = keys::ssh_dir().unwrap_or_default();
        let found = match purpose {
            Purpose::Install { .. } => keys::local_keys(&dir),
            _ => Vec::new(),
        };
        // The usual name if it is free: ssh finds it by itself.
        let path = std::iter::once("id_ed25519".to_string())
            .chain((1..100).map(|n| format!("id_ed25519_{n}")))
            .map(|n| dir.join(n))
            .find(|p| !p.exists())
            .unwrap_or_else(|| dir.join("id_ed25519_new"));
        let var = |n: &[&str]| n.iter().find_map(|v| std::env::var(v).ok());
        let user = var(&["USER", "USERNAME"]).unwrap_or_else(|| "me".into());
        let comment = match var(&["HOSTNAME", "COMPUTERNAME"]) {
            Some(h) => format!("{user}@{h}"),
            None => user,
        };
        Self {
            purpose,
            chosen: (!found.is_empty()).then_some(0),
            found,
            path: path.display().to_string(),
            comment,
            passphrase: Default::default(),
            repeat: Default::default(),
            step: Step::Form,
            key: None,
            error: None,
        }
    }

    fn busy(&self) -> bool {
        matches!(self.step, Step::Creating | Step::Opening | Step::Sending)
    }

    fn fail(&mut self, e: impl Into<String>) {
        self.error = Some(e.into());
        self.step = Step::Form;
    }
}

enum Pick {
    Go,
    Close,
}

pub fn show(ctx: &egui::Context, app: &mut RustermXApp) {
    advance(app);
    let t = app.chrome;
    let target = match app.view.key_dialog.as_ref().map(|d| d.purpose) {
        None => return,
        Some(Purpose::Install { session, .. }) => app.sessions.get(session).map(|s| s.endpoint()),
        Some(_) => None,
    };
    let Some(d) = app.view.key_dialog.as_mut() else {
        return;
    };
    let mut pick = None;
    let mut copied = None;
    let modal = egui::Modal::new(Id::unique("key_dialog"))
        .frame(widgets::dialog_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width(520.0);
            let title = match &target {
                Some(e) => format!("Log in to {e} with a key"),
                None => "New SSH key".into(),
            };
            ui.label(RichText::new(title).font(style::font_title(ui)));
            ui.add_space(6.0);
            if d.step == Step::Done {
                done(ui, &t, d, &mut copied);
                ui.add_space(10.0);
                if widgets::primary_button(ui, &t, "Close").clicked() {
                    pick = Some(Pick::Close);
                }
                return;
            }
            let busy = d.busy();
            ui.add_enabled_ui(!busy, |ui| form(ui, &t, d));
            if let Some(e) = &d.error {
                ui.add_space(6.0);
                ui.label(RichText::new(e).color(t.err));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if busy {
                    super::background::busy_line(
                        ui,
                        match d.step {
                            Step::Creating => "Creating the key…",
                            Step::Opening => "Opening the server's file access…",
                            _ => "Adding the key on the server…",
                        },
                    );
                } else {
                    let label = match (d.purpose, d.chosen) {
                        (Purpose::Install { .. }, Some(_)) => "Install on server",
                        (Purpose::Install { .. }, None) => "Create and install",
                        _ => "Create key",
                    };
                    if widgets::primary_button(ui, &t, label).clicked() {
                        pick = Some(Pick::Go);
                    }
                }
                if widgets::secondary_button(ui, "Cancel").clicked() {
                    pick = Some(Pick::Close);
                }
            });
        });
    if modal.should_close() {
        pick = Some(Pick::Close);
    }
    if let Some(text) = copied {
        app.clipboard.write(text);
    }
    match pick {
        Some(Pick::Close) => app.view.key_dialog = None,
        Some(Pick::Go) => begin(app),
        None => {}
    }
}

fn form(ui: &mut egui::Ui, t: &Tokens, d: &mut KeyDialog) {
    if matches!(d.purpose, Purpose::Install { .. }) {
        ui.label(
            RichText::new(
                "The public key is added to ~/.ssh/authorized_keys on the server. The private \
                 key stays on this computer. Your password keeps working.",
            )
            .color(t.text_secondary),
        );
        ui.add_space(8.0);
        egui::ScrollArea::vertical()
            .max_height(140.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (i, k) in d.found.iter().enumerate() {
                    ui.radio_value(&mut d.chosen, Some(i), k.path.display().to_string());
                }
                ui.radio_value(&mut d.chosen, None, "Create a new key");
            });
        ui.add_space(8.0);
    }
    if d.chosen.is_some() {
        return;
    }
    egui::Grid::new("new_key")
        .num_columns(2)
        .spacing([16.0, 10.0])
        .show(ui, |ui| {
            ui.label("Save as");
            ui.add(egui::TextEdit::singleline(&mut d.path).desired_width(340.0));
            ui.end_row();
            ui.label("Comment");
            ui.add(egui::TextEdit::singleline(&mut d.comment).desired_width(340.0));
            ui.end_row();
            ui.label("Passphrase");
            ui.add(
                egui::TextEdit::singleline(&mut *d.passphrase)
                    .password(true)
                    .hint_text("recommended")
                    .desired_width(240.0),
            );
            ui.end_row();
            ui.label("Repeat");
            ui.add(
                egui::TextEdit::singleline(&mut *d.repeat)
                    .password(true)
                    .desired_width(240.0),
            );
            ui.end_row();
        });
    ui.add_space(4.0);
    if d.passphrase.is_empty() {
        ui.label(
            RichText::new("Without a passphrase, anyone who copies the file can log in with it.")
                .small()
                .color(t.warn),
        );
    } else {
        ui.label(widgets::meta(
            "It cannot be recovered. RustermX can remember it when you connect.",
            t,
        ));
    }
}

fn done(ui: &mut egui::Ui, t: &Tokens, d: &KeyDialog, copied: &mut Option<String>) {
    let Some(k) = &d.key else { return };
    ui.label(format!("Saved as {}", k.path.display()));
    ui.add_space(6.0);
    ui.label(RichText::new("Public key (this is what a server needs):").color(t.text_secondary));
    egui::Frame::NONE
        .fill(t.bg_input)
        .corner_radius(super::tokens::radius::CONTROL)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(RichText::new(&k.public).monospace()).wrap());
        });
    ui.add_space(6.0);
    if widgets::secondary_button(ui, "Copy public key").clicked() {
        *copied = Some(k.public.clone());
    }
}

/// The user pressed the button.
fn begin(app: &mut RustermXApp) {
    let Some(d) = app.view.key_dialog.as_mut() else {
        return;
    };
    d.error = None;
    if let Some(k) = d.chosen.and_then(|i| d.found.get(i)) {
        d.key = Some(k.clone());
        d.step = Step::Opening;
        return;
    }
    if *d.passphrase != *d.repeat {
        d.error = Some("The two passphrases differ.".into());
        return;
    }
    let path = PathBuf::from(d.path.trim());
    if !path.is_absolute() {
        d.error = Some("Enter the full path of the new key file.".into());
        return;
    }
    let (comment, pass) = (d.comment.clone(), d.passphrase.clone());
    d.step = Step::Creating;
    app.in_background(
        move || keys::create(&path, &comment, &pass).map_err(|e| format!("{e:#}")),
        |app, r| {
            let Some(d) = app.view.key_dialog.as_mut() else {
                // Closed meanwhile; the files exist, so say so.
                if let Some(Ok(k)) = r {
                    app.notify(
                        Level::Info,
                        format!("SSH key saved as {}", k.path.display()),
                    );
                }
                return;
            };
            match r {
                Some(Ok(k)) => {
                    d.passphrase = Default::default();
                    d.repeat = Default::default();
                    // Trying again uses this key instead of making another.
                    d.found.push(k.clone());
                    d.chosen = Some(d.found.len() - 1);
                    d.key = Some(k.clone());
                    d.step = match d.purpose {
                        Purpose::Install { .. } => Step::Opening,
                        _ => Step::Done,
                    };
                    if d.purpose == Purpose::ForEditor {
                        if let Some(s) = app.edited_session() {
                            s.auth = AuthMethod::PublicKey;
                            s.private_key_path = Some(k.path);
                        }
                    }
                }
                Some(Err(e)) => d.fail(e),
                None => d.fail("The key could not be created."),
            }
        },
    );
}

/// Goes on once the tab has file access.
fn advance(app: &mut RustermXApp) {
    let Some(d) = app
        .view
        .key_dialog
        .as_mut()
        .filter(|d| d.step == Step::Opening)
    else {
        return;
    };
    let (Purpose::Install { tab, session }, Some(key)) = (d.purpose, d.key.clone()) else {
        return;
    };
    let Some(term) = app.terminals.get_mut(&tab).filter(|t| t.state.is_open()) else {
        d.fail("The connection was closed.");
        return;
    };
    let sftp = match (&term.sftp, &term.sftp_error) {
        (Some(Remote::Sftp(s)), _) => s.clone(),
        (Some(_), _) => {
            d.fail("This is not an SSH connection.");
            return;
        }
        (None, Some(e)) if !term.sftp_pending => {
            let e = e.clone();
            term.sftp_error = None;
            d.fail(format!("The server's file access is needed for this: {e}"));
            return;
        }
        (None, _) => {
            term.request_sftp();
            return;
        }
    };
    d.step = Step::Sending;
    let public = key.public.clone();
    app.in_background(
        move || {
            let work = async {
                tokio::time::timeout(
                    std::time::Duration::from_secs(30),
                    keys::install(&sftp, &public),
                )
                .await
                .map_err(|_| "the server did not answer".to_string())?
                .map_err(|e| format!("{e:#}"))
            };
            crate::ssh::runtime().block_on(work)
        },
        move |app, r| match r {
            Some(Ok(done)) => {
                app.use_key(session, key.path);
                app.view.key_dialog = None;
                let what = if done.added {
                    "Key installed. The session now logs in with it."
                } else {
                    "The server already had this key. The session now logs in with it."
                };
                app.notify(Level::Success, what);
                if let Some(p) = done.loose {
                    app.notify(
                        Level::Warning,
                        format!(
                            "Others may write to {p} on the server, so it may ignore the key. \
                             “chmod go-w {p}” fixes that."
                        ),
                    );
                }
            }
            r => {
                let e = r.and_then(Result::err);
                let e = e.unwrap_or_else(|| "The key could not be installed.".into());
                match app.view.key_dialog.as_mut() {
                    Some(d) => d.fail(e),
                    None => app.notify(Level::Error, format!("Key not installed: {e}")),
                }
            }
        },
    );
}

impl RustermXApp {
    /// Makes a saved session log in with this key file.
    fn use_key(&mut self, session: Uuid, path: PathBuf) {
        let Some(mut s) = self.sessions.get(session).cloned() else {
            return;
        };
        // A saved passphrase belongs to the key used before.
        let other = s.private_key_path.as_ref() != Some(&path);
        s.auth = AuthMethod::PublicKey;
        s.private_key_path = Some(path);
        let stale = other && s.saved_secrets.contains(&SecretKind::Passphrase);
        self.sessions.update(s);
        if stale {
            self.forget_secrets(session, vec![SecretKind::Passphrase]);
        }
    }
}
