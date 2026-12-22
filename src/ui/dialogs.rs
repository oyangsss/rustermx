//! Modal dialogs. Only one is open at a time (`ViewState::dialog`).

use super::actions::Action;
use super::session_editor::{self, SessionEditor};
use super::tokens::Tokens;
use super::widgets;
use crate::app::NexTermApp;
use crate::core::session::{normalize_group, parent_group};
use crate::core::settings::AppSettings;
use crate::session::exporter::{ExportBundle, ExportSelection, ImportOptions};
use crate::session::manager::SessionStore;
use crate::themes::manager::ThemeManager;
use eframe::egui::{self, Id, Key, RichText, Ui};
use uuid::Uuid;

pub struct ImportPreview {
    pub file_name: String,
    pub bundle: ExportBundle,
    pub duplicates: Vec<bool>,
    pub opts: ImportOptions,
}

/// Encrypted-export choice of the export dialog.
#[derive(Default)]
pub struct SecureExport {
    pub enabled: bool,
    pub passphrase: zeroize::Zeroizing<String>,
    pub confirm: zeroize::Zeroizing<String>,
    pub error: Option<String>,
}

pub enum Dialog {
    SessionEditor(Box<SessionEditor>),
    ConfirmDeleteSession {
        id: Uuid,
        name: String,
    },
    RenameSession {
        id: Uuid,
        name: String,
    },
    NewGroup {
        parent: String,
        name: String,
    },
    RenameGroup {
        old: String,
        name: String,
    },
    ConfirmDeleteGroup {
        path: String,
        count: usize,
    },
    ExportOptions {
        selection: ExportSelection,
        include_themes: bool,
        include_settings: bool,
        secure: SecureExport,
    },
    ImportPreview(Box<ImportPreview>),
    WindTermImport(Box<super::windterm_import::WindTermPreview>),
    About,
    /// Quitting would close `open` live connections.
    ConfirmQuit {
        open: usize,
    },
    /// Closing these tabs would end `live` connections.
    ConfirmCloseTabs {
        ids: Vec<u64>,
        live: usize,
    },
    /// Reconnecting this tab ends its live connection first.
    ConfirmReconnect {
        id: u64,
    },
    /// Rename a tab (empty = back to the session name).
    RenameTab {
        id: u64,
        name: String,
    },
}

/// Read-only app state plus the action queue, handed to dialogs.
pub struct DialogCtx<'a> {
    pub sessions: &'a SessionStore,
    pub themes: &'a ThemeManager,
    pub settings: &'a AppSettings,
    pub actions: &'a mut Vec<Action>,
    pub chrome: Tokens,
}

enum Outcome {
    Keep,
    Close,
    ConfirmImport,
    ConfirmWindTerm,
}

pub fn show(ctx: &egui::Context, app: &mut NexTermApp) {
    let Some(mut dialog) = app.view.dialog.take() else {
        return;
    };
    let mut dc = DialogCtx {
        sessions: &app.sessions,
        themes: &app.themes,
        settings: &app.settings,
        actions: &mut app.actions,
        chrome: app.chrome,
    };
    let outcome = match &mut dialog {
        Dialog::SessionEditor(ed) => {
            if session_editor::show(ctx, ed, &mut dc) {
                Outcome::Keep
            } else {
                Outcome::Close
            }
        }
        Dialog::ConfirmDeleteSession { id, name } => confirm(
            ctx,
            &dc.chrome,
            "Delete session",
            &format!("Delete “{name}”? The saved configuration is removed permanently."),
            "Delete",
        )
        .map_or(Outcome::Keep, |yes| {
            if yes {
                dc.actions.push(Action::DeleteSession(*id));
            }
            Outcome::Close
        }),
        Dialog::RenameSession { id, name } => {
            text_prompt(ctx, &dc.chrome, "Rename session", "Name", name).map_or(
                Outcome::Keep,
                |ok| {
                    if ok && !name.trim().is_empty() {
                        dc.actions
                            .push(Action::RenameSession(*id, name.trim().to_string()));
                    }
                    Outcome::Close
                },
            )
        }
        Dialog::NewGroup { parent, name } => {
            let label = if parent.is_empty() {
                "New group".to_string()
            } else {
                format!("New group in “{parent}”")
            };
            text_prompt(ctx, &dc.chrome, &label, "Name", name).map_or(Outcome::Keep, |ok| {
                let path = normalize_group(&format!("{parent}/{}", name.replace('/', " ")));
                if ok && !name.trim().is_empty() {
                    dc.actions.push(Action::CreateGroup(path));
                }
                Outcome::Close
            })
        }
        Dialog::RenameGroup { old, name } => {
            text_prompt(ctx, &dc.chrome, "Rename or move group", "Full path", name).map_or(
                Outcome::Keep,
                |ok| {
                    if ok {
                        dc.actions
                            .push(Action::RenameGroup(old.clone(), name.clone()));
                    }
                    Outcome::Close
                },
            )
        }
        Dialog::ConfirmDeleteGroup { path, count } => {
            let parent = parent_group(path);
            let target = if parent.is_empty() {
                "the top level".to_string()
            } else {
                format!("“{parent}”")
            };
            confirm(
                ctx,
                &dc.chrome,
                "Delete group",
                &format!(
                    "Delete the group “{path}”? Its {count} session(s) and subgroups are kept and move to {target}."
                ),
                "Delete group",
            )
            .map_or(Outcome::Keep, |yes| {
                if yes {
                    dc.actions.push(Action::DeleteGroup(path.clone()));
                }
                Outcome::Close
            })
        }
        Dialog::ExportOptions {
            selection,
            include_themes,
            include_settings,
            secure,
        } => export_options(
            ctx,
            &mut dc,
            selection,
            include_themes,
            include_settings,
            secure,
        ),
        Dialog::ImportPreview(p) => import_preview(ctx, &dc, p),
        Dialog::WindTermImport(p) => {
            use super::windterm_import::{show, PreviewResult};
            match show(ctx, &dc.chrome, dc.sessions, p) {
                PreviewResult::Open => Outcome::Keep,
                PreviewResult::Cancel => Outcome::Close,
                PreviewResult::Import => Outcome::ConfirmWindTerm,
            }
        }
        Dialog::About => about(ctx, &dc.chrome),
        Dialog::ConfirmCloseTabs { ids, live } => confirm(
            ctx,
            &dc.chrome,
            &format!("Close {} tab(s)", ids.len()),
            &format!("{live} of them are connected. Closing them ends those connections."),
            "Close",
        )
        .map_or(Outcome::Keep, |yes| {
            if yes {
                dc.actions.push(Action::CloseTabs(std::mem::take(ids)));
            }
            Outcome::Close
        }),
        Dialog::ConfirmReconnect { id } => confirm(
            ctx,
            &dc.chrome,
            "Reconnect",
            "This tab is connected. Reconnecting ends the current connection and its running programs.",
            "Reconnect",
        )
        .map_or(Outcome::Keep, |yes| {
            if yes {
                dc.actions.push(Action::Connect(*id));
            }
            Outcome::Close
        }),
        Dialog::RenameTab { id, name } => {
            text_prompt(ctx, &dc.chrome, "Rename tab", "Name (empty = session name)", name)
                .map_or(Outcome::Keep, |ok| {
                    if ok {
                        dc.actions.push(Action::RenameTab(*id, Some(name.clone())));
                    }
                    Outcome::Close
                })
        }
        Dialog::ConfirmQuit { open } => confirm(
            ctx,
            &dc.chrome,
            "Quit NexTerm",
            &format!("{open} connection(s) are still open. Quitting closes them."),
            "Quit",
        )
        .map_or(Outcome::Keep, |yes| {
            if yes {
                dc.actions.push(Action::ConfirmQuit);
            }
            Outcome::Close
        }),
    };
    match outcome {
        Outcome::Keep => {
            if app.view.dialog.is_none() {
                app.view.dialog = Some(dialog);
            }
        }
        Outcome::Close => {}
        Outcome::ConfirmImport => {
            if let Dialog::ImportPreview(p) = dialog {
                let p = *p;
                app.actions
                    .push(Action::ConfirmImport(Box::new(p.bundle), p.opts));
            }
        }
        Outcome::ConfirmWindTerm => {
            if let Dialog::WindTermImport(p) = dialog {
                let (bundle, warnings) = p.import.to_bundle();
                // Selection already decided what to do with duplicates.
                let opts = ImportOptions {
                    skip_duplicates: false,
                    import_themes: false,
                    import_settings: false,
                };
                app.actions
                    .push(Action::ConfirmImport(Box::new(bundle), opts));
                for w in warnings {
                    app.actions
                        .push(Action::Notify(crate::core::event::Level::Warning, w));
                }
            }
        }
    }
}

fn buttons(ui: &mut Ui, chrome: &Tokens, ok: &str, danger: bool) -> Option<bool> {
    let mut result = None;
    ui.add_space(10.0);
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let r = if danger {
            widgets::danger_button(ui, chrome, ok)
        } else {
            widgets::primary_button(ui, chrome, ok)
        };
        if r.clicked() {
            result = Some(true);
        }
        if widgets::secondary_button(ui, "Cancel").clicked() {
            result = Some(false);
        }
    });
    result
}

/// `Some(true)` confirmed, `Some(false)` cancelled, `None` still open.
fn confirm(
    ctx: &egui::Context,
    chrome: &Tokens,
    title: &str,
    body: &str,
    ok: &str,
) -> Option<bool> {
    let mut result = None;
    let m = egui::Modal::new(Id::unique(("confirm", title)))
        .frame(widgets::dialog_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width(420.0);
            ui.label(RichText::new(title).heading().strong());
            ui.add_space(6.0);
            ui.label(body);
            result = buttons(ui, chrome, ok, true);
        });
    if m.should_close() && result.is_none() {
        result = Some(false);
    }
    result
}

fn text_prompt(
    ctx: &egui::Context,
    chrome: &Tokens,
    title: &str,
    label: &str,
    value: &mut String,
) -> Option<bool> {
    let mut result = None;
    let m = egui::Modal::new(Id::unique(("prompt", title)))
        .frame(widgets::dialog_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width(420.0);
            ui.label(RichText::new(title).heading().strong());
            ui.add_space(8.0);
            ui.label(label);
            let r = ui.add(egui::TextEdit::singleline(value).desired_width(f32::INFINITY));
            if !r.has_focus() && !r.lost_focus() && ui.memory(|m| m.focused().is_none()) {
                r.request_focus();
            }
            if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                result = Some(true);
            }
            if let Some(b) = buttons(ui, chrome, "OK", false) {
                result = Some(b);
            }
        });
    if m.should_close() && result.is_none() {
        result = Some(false);
    }
    result
}

fn export_options(
    ctx: &egui::Context,
    dc: &mut DialogCtx,
    selection: &mut ExportSelection,
    include_themes: &mut bool,
    include_settings: &mut bool,
    secure: &mut SecureExport,
) -> Outcome {
    let chrome = dc.chrome;
    let what = match selection {
        ExportSelection::All => format!("All {} saved session(s)", dc.sessions.len()),
        ExportSelection::Group(g) => {
            format!("Group “{g}” ({} session(s))", dc.sessions.count_within(g))
        }
        ExportSelection::Sessions(ids) => match ids.as_slice() {
            [one] => format!(
                "Session “{}”",
                dc.sessions
                    .get(*one)
                    .map(|s| s.name.as_str())
                    .unwrap_or("?")
            ),
            many => format!("{} sessions", many.len()),
        },
    };
    let with_secrets = selection_ids(dc.sessions, selection)
        .iter()
        .filter_map(|id| dc.sessions.get(*id))
        .filter(|s| !s.saved_secrets.is_empty())
        .count();
    let custom = dc.themes.custom().len();
    let mut result = None;
    let m = egui::Modal::new(Id::unique("export_options"))
        .frame(widgets::dialog_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width(460.0);
            ui.label(RichText::new("Export sessions").heading().strong());
            ui.add_space(6.0);
            ui.label(what);
            ui.add_space(6.0);
            ui.add_enabled(
                custom > 0,
                egui::Checkbox::new(include_themes, format!("Include custom themes ({custom})")),
            );
            ui.checkbox(include_settings, "Include application settings");
            ui.checkbox(
                &mut secure.enabled,
                format!(
                "Encrypt with a passphrase and include saved passwords ({with_secrets} session(s))"
            ),
            );
            let mut enter = false;
            if secure.enabled {
                ui.add_space(4.0);
                ui.label("Passphrase");
                ui.add(
                    egui::TextEdit::singleline(&mut *secure.passphrase)
                        .password(true)
                        .desired_width(f32::INFINITY),
                );
                ui.label("Repeat passphrase");
                let r = ui.add(
                    egui::TextEdit::singleline(&mut *secure.confirm)
                        .password(true)
                        .desired_width(f32::INFINITY),
                );
                enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if let Some(e) = &secure.error {
                    ui.label(RichText::new(e).color(chrome.err));
                }
                ui.label(
                RichText::new(
                    "The file is encrypted (Argon2id + ChaCha20-Poly1305). Without the passphrase \
                     it cannot be opened, and NexTerm cannot recover it.",
                )
                .small()
                .color(chrome.text_secondary),
            );
            } else {
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "A plain export never contains passwords, passphrases or private keys.",
                    )
                    .small()
                    .color(chrome.text_secondary),
                );
            }
            result = buttons(ui, &chrome, "Export…", false);
            if enter {
                result = Some(true);
            }
        });
    let close = m.should_close() && result.is_none();
    match result {
        Some(true) => {
            let passphrase = if secure.enabled {
                let min = crate::session::exporter::MIN_PASSPHRASE_LEN;
                if secure.passphrase.chars().count() < min {
                    secure.error = Some(format!("Use at least {min} characters."));
                    return Outcome::Keep;
                }
                if *secure.passphrase != *secure.confirm {
                    secure.error = Some("The two passphrases do not match.".into());
                    return Outcome::Keep;
                }
                Some(std::mem::take(&mut secure.passphrase))
            } else {
                None
            };
            dc.actions.push(Action::Export {
                selection: selection.clone(),
                include_themes: *include_themes && custom > 0,
                include_settings: *include_settings,
                passphrase,
            });
            Outcome::Close
        }
        Some(false) => Outcome::Close,
        None if close => Outcome::Close,
        None => Outcome::Keep,
    }
}

/// Ids of the sessions an export selection covers.
pub fn selection_ids(
    sessions: &crate::session::manager::SessionStore,
    selection: &ExportSelection,
) -> Vec<Uuid> {
    match selection {
        ExportSelection::All => sessions.all().iter().map(|s| s.id).collect(),
        ExportSelection::Group(g) => sessions
            .all()
            .iter()
            .filter(|s| crate::core::session::group_is_within(&s.group, g))
            .map(|s| s.id)
            .collect(),
        ExportSelection::Sessions(ids) => ids.clone(),
    }
}

fn import_preview(ctx: &egui::Context, dc: &DialogCtx, p: &mut ImportPreview) -> Outcome {
    let chrome = dc.chrome;
    let total = p.bundle.sessions.len();
    let dups = p.duplicates.iter().filter(|d| **d).count();
    let mut result = None;
    let m = egui::Modal::new(Id::unique("import_preview"))
        .frame(widgets::dialog_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width(560.0);
            ui.label(RichText::new("Import NexTerm backup").heading().strong());
            ui.label(RichText::new(&p.file_name).color(chrome.text_secondary));
            ui.add_space(8.0);
            egui::Grid::new("import_summary")
                .num_columns(2)
                .spacing([16.0, 4.0])
                .show(ui, |ui| {
                    widgets::kv(ui, &chrome, "Sessions in file", total.to_string());
                    widgets::kv(ui, &chrome, "Already present", dups.to_string());
                    widgets::kv(ui, &chrome, "Groups", p.bundle.groups.len().to_string());
                    widgets::kv(
                        ui,
                        &chrome,
                        "Custom themes",
                        p.bundle.themes.len().to_string(),
                    );
                    if !p.bundle.secrets.is_empty() {
                        widgets::kv(
                            ui,
                            &chrome,
                            "Saved passwords",
                            p.bundle.secrets.len().to_string(),
                        );
                    }
                    widgets::kv(
                        ui,
                        &chrome,
                        "Settings included",
                        if p.bundle.settings.is_some() {
                            "Yes"
                        } else {
                            "No"
                        },
                    );
                    if !p.bundle.app_version.is_empty() {
                        widgets::kv(
                            ui,
                            &chrome,
                            "Created by",
                            format!("NexTerm {}", p.bundle.app_version),
                        );
                    }
                });
            for w in &p.bundle.warnings {
                ui.label(RichText::new(w.to_string()).color(chrome.warn));
            }
            ui.add_space(8.0);
            egui::ScrollArea::vertical()
                .id_salt("import_list")
                .max_height(220.0)
                .show(ui, |ui| {
                    for (s, dup) in p.bundle.sessions.iter().zip(&p.duplicates) {
                        ui.horizontal(|ui| {
                            widgets::protocol_badge(ui, s.protocol);
                            ui.label(&s.name);
                            ui.label(
                                RichText::new(s.endpoint())
                                    .color(chrome.text_secondary)
                                    .small(),
                            );
                            if *dup {
                                ui.label(RichText::new("duplicate").small().color(chrome.warn));
                            }
                        });
                    }
                });
            ui.add_space(8.0);
            ui.checkbox(
                &mut p.opts.skip_duplicates,
                "Skip sessions that already exist",
            );
            ui.add_enabled(
                !p.bundle.themes.is_empty(),
                egui::Checkbox::new(&mut p.opts.import_themes, "Import custom themes"),
            );
            ui.add_enabled(
                p.bundle.settings.is_some(),
                egui::Checkbox::new(
                    &mut p.opts.import_settings,
                    "Replace my settings with the ones in the file",
                ),
            );
            result = buttons(ui, &chrome, "Import", false);
        });
    match result {
        Some(true) => Outcome::ConfirmImport,
        Some(false) => Outcome::Close,
        None if m.should_close() => Outcome::Close,
        None => Outcome::Keep,
    }
}

fn about(ctx: &egui::Context, chrome: &Tokens) -> Outcome {
    let mut close = false;
    let m = egui::Modal::new(Id::unique("about"))
        .frame(widgets::dialog_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width(400.0);
            ui.horizontal(|ui| {
                widgets::logo(ui, 44.0, chrome);
                ui.vertical(|ui| {
                    ui.label(RichText::new("NexTerm").heading().strong());
                    ui.label(
                        RichText::new(format!("Version {}", crate::APP_VERSION))
                            .color(chrome.text_secondary),
                    );
                });
            });
            ui.add_space(8.0);
            ui.label("A lightweight, native SSH, SFTP and FTP client written in Rust.");
            ui.label(RichText::new(crate::BUILD_MILESTONE).color(chrome.text_secondary));
            ui.add_space(8.0);
            close = widgets::primary_button(ui, chrome, "Close").clicked();
        });
    if close || m.should_close() {
        Outcome::Close
    } else {
        Outcome::Keep
    }
}
