//! Create / edit session dialog.

use super::actions::Action;
use super::background::PathTarget;
use super::dialogs::DialogCtx;
use super::widgets;
use crate::core::forward::{ForwardKind, PortForward};
use crate::core::session::{
    AuthMethod, CredentialState, Protocol, ProxyKind, SecretKind, SessionConfig,
};
use crate::core::settings::{MAX_FONT_SIZE, MIN_FONT_SIZE};
use eframe::egui::{self, Id, RichText, Ui};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    General,
    Auth,
    Connection,
    Forwarding,
    Terminal,
    Notes,
}

impl Section {
    const ALL: [Section; 6] = [
        Section::General,
        Section::Auth,
        Section::Connection,
        Section::Forwarding,
        Section::Terminal,
        Section::Notes,
    ];
    fn label(self) -> &'static str {
        match self {
            Section::General => "General",
            Section::Auth => "Authentication",
            Section::Connection => "Connection",
            Section::Forwarding => "Port forwarding",
            Section::Terminal => "Terminal",
            Section::Notes => "Notes & tags",
        }
    }
}

const TERMINAL_TYPES: &[&str] = &[
    "xterm-256color",
    "xterm",
    "screen-256color",
    "tmux-256color",
    "linux",
    "vt220",
    "vt100",
];

pub struct SessionEditor {
    pub draft: SessionConfig,
    pub is_new: bool,
    section: Section,
    tags_text: String,
    errors: Vec<String>,
    focus_name: bool,
}

impl SessionEditor {
    pub fn new(draft: SessionConfig, is_new: bool) -> Self {
        Self {
            tags_text: draft.tags.join(", "),
            draft,
            is_new,
            section: Section::General,
            errors: Vec::new(),
            focus_name: true,
        }
    }

    /// Opened at the port forwardings.
    pub fn forwards_of(draft: SessionConfig) -> Self {
        Self {
            section: Section::Forwarding,
            focus_name: false,
            ..Self::new(draft, false)
        }
    }
}

/// Returns `true` while the dialog should stay open.
pub fn show(ctx: &egui::Context, ed: &mut SessionEditor, dc: &mut DialogCtx) -> bool {
    let chrome = dc.chrome;
    let mut keep = true;
    let mut save = false;
    let modal = egui::Modal::new(Id::unique("session_editor"))
        .frame(widgets::dialog_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width(640.0);
            let title = if ed.is_new {
                format!("New {} session", ed.draft.protocol.short())
            } else {
                "Edit session".to_string()
            };
            ui.horizontal(|ui| {
                widgets::protocol_badge(ui, ed.draft.protocol);
                ui.label(RichText::new(title).heading().strong());
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                for s in Section::ALL {
                    if s == Section::Auth && ed.draft.protocol == Protocol::LocalShell {
                        continue;
                    }
                    if s == Section::Forwarding && !ed.draft.protocol.is_ssh_based() {
                        continue;
                    }
                    ui.selectable_value(&mut ed.section, s, s.label());
                }
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt("session_editor_scroll")
                .max_height(420.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.add_space(4.0);
                    match ed.section {
                        Section::General => general(ui, ed, dc),
                        Section::Auth => auth(ui, ed, dc),
                        Section::Connection => connection(ui, ed, dc),
                        Section::Forwarding => forwarding(ui, ed, dc),
                        Section::Terminal => terminal(ui, ed, dc),
                        Section::Notes => notes(ui, ed),
                    }
                    ui.add_space(4.0);
                });
            ui.separator();
            for e in &ed.errors {
                ui.label(RichText::new(format!("•  {e}")).color(chrome.err));
            }
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Passwords are never written to the session file.")
                        .small()
                        .color(chrome.text_secondary),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::primary_button(
                        ui,
                        &chrome,
                        if ed.is_new { "Create" } else { "Save" },
                    )
                    .clicked()
                    {
                        save = true;
                    }
                    if widgets::secondary_button(ui, "Cancel").clicked() {
                        keep = false;
                    }
                });
            });
            if ui.input(|i| i.key_pressed(egui::Key::Enter) && i.modifiers.command) {
                save = true;
            }
        });
    if modal.should_close() {
        keep = false;
    }
    if save {
        ed.draft.tags = ed
            .tags_text
            .split(',')
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        ed.draft.name = ed.draft.name.trim().to_string();
        ed.draft.host = ed.draft.host.trim().to_string();
        ed.errors = ed.draft.validate();
        if ed.errors.is_empty() {
            dc.actions
                .push(Action::SaveSession(Box::new(ed.draft.clone())));
            keep = false;
        }
    }
    keep
}

fn grid(ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui)) {
    egui::Grid::new(id)
        .num_columns(2)
        .spacing([16.0, 10.0])
        .min_col_width(130.0)
        .show(ui, add);
}

fn general(ui: &mut Ui, ed: &mut SessionEditor, dc: &mut DialogCtx) {
    let chrome = dc.chrome;
    let groups = dc.sessions.groups();
    let d = &mut ed.draft;
    grid(ui, "ed_general", |ui| {
        ui.label("Name");
        let r = ui.add(
            egui::TextEdit::singleline(&mut d.name)
                .hint_text("e.g. Production web 01")
                .desired_width(360.0),
        );
        if ed.focus_name {
            r.request_focus();
            ed.focus_name = false;
        }
        ui.end_row();

        ui.label("Protocol");
        let before = d.protocol;
        egui::ComboBox::from_id_salt("ed_protocol")
            .selected_text(d.protocol.label())
            .width(220.0)
            .show_ui(ui, |ui| {
                for p in Protocol::ALL {
                    ui.selectable_value(&mut d.protocol, p, p.label());
                }
            });
        if d.protocol != before && (d.port == before.default_port() || d.port == 0) {
            d.port = d.protocol.default_port();
        }
        ui.end_row();

        if d.protocol.needs_host() {
            ui.label("Host");
            ui.add(
                egui::TextEdit::singleline(&mut d.host)
                    .hint_text("hostname or IP address")
                    .desired_width(360.0),
            );
            ui.end_row();
            ui.label("Port");
            ui.add(
                egui::DragValue::new(&mut d.port)
                    .range(1..=65535)
                    .speed(1.0),
            );
            ui.end_row();
            ui.label("Username");
            ui.add(egui::TextEdit::singleline(&mut d.username).desired_width(240.0));
            ui.end_row();
        }

        ui.label("Group");
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut d.group)
                    .hint_text("e.g. Production/Web  (empty = top level)")
                    .desired_width(300.0),
            );
            egui::containers::menu::MenuButton::from_button(super::icons::ghost(
                super::icons::Icon::ChevronDown,
            ))
            .ui(ui, |ui| {
                if widgets::button(ui, "(top level)").clicked() {
                    d.group.clear();
                    ui.close();
                }
                for g in &groups {
                    if widgets::button(ui, g.as_str()).clicked() {
                        d.group = g.clone();
                        ui.close();
                    }
                }
            });
        });
        ui.end_row();

        ui.label("Operating system");
        ui.horizontal(|ui| {
            let guessed = d.os();
            let shown = if d.os_kind == crate::core::session::OsKind::Auto {
                format!("Auto ({})", guessed.label())
            } else {
                d.os_kind.label().to_string()
            };
            egui::ComboBox::from_id_salt("session_os")
                .selected_text(shown)
                .width(180.0)
                .show_ui(ui, |ui| {
                    for os in crate::core::session::OsKind::ALL {
                        ui.selectable_value(&mut d.os_kind, *os, os.label());
                    }
                });
            ui.label(
                RichText::new("Sets the icon in the session list")
                    .small()
                    .color(dc.chrome.text_muted),
            );
        });
        ui.end_row();

        ui.label("");
        ui.checkbox(&mut d.favorite, "Favorite");
        ui.end_row();

        if d.protocol.is_ftp_based() {
            ui.label("Transfer mode");
            ui.horizontal(|ui| {
                ui.radio_value(&mut d.ftp.passive, true, "Passive");
                ui.radio_value(&mut d.ftp.passive, false, "Active");
            });
            ui.end_row();
            if d.protocol != Protocol::Ftp {
                ui.label("TLS");
                ui.checkbox(&mut d.ftp.verify_tls, "Verify server certificate");
                ui.end_row();
            }
        }
    });
    if d.protocol == Protocol::Ftp {
        ui.add_space(6.0);
        ui.label(
            RichText::new("Plain FTP is unencrypted: credentials and data are sent in clear text. Prefer SFTP or FTPS.")
                .color(chrome.warn),
        );
    }
    if d.protocol.is_ftp_based() && d.protocol != Protocol::Ftp && !d.ftp.verify_tls {
        ui.add_space(6.0);
        ui.label(
            RichText::new("Certificate verification is off: the connection can be intercepted.")
                .color(chrome.warn),
        );
    }
}

fn auth(ui: &mut Ui, ed: &mut SessionEditor, dc: &mut DialogCtx) {
    let chrome = dc.chrome;
    let d = &mut ed.draft;
    if d.protocol.is_ftp_based() {
        ui.label("FTP and FTPS log in with username and password. The password is asked for when you connect.");
    } else {
        grid(ui, "ed_auth", |ui| {
            ui.label("Method");
            ui.vertical(|ui| {
                for m in AuthMethod::ALL {
                    ui.radio_value(&mut d.auth, m, m.label());
                }
            });
            ui.end_row();
            if d.auth == AuthMethod::PublicKey {
                ui.label("Private key");
                ui.horizontal(|ui| {
                    let mut text = d
                        .private_key_path
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default();
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut text)
                                .hint_text("~/.ssh/id_ed25519")
                                .desired_width(270.0),
                        )
                        .changed()
                    {
                        d.private_key_path =
                            (!text.trim().is_empty()).then(|| PathBuf::from(text.trim()));
                    }
                    if widgets::button(ui, "Browse…").clicked() {
                        dc.actions.push(Action::ChoosePath(PathTarget::PrivateKey));
                    }
                    if widgets::button(ui, "New…")
                        .on_hover_text("Create an SSH key")
                        .clicked()
                    {
                        dc.actions
                            .push(Action::OpenKeyDialog(super::key_dialog::Purpose::ForEditor));
                    }
                });
                ui.end_row();
            }
        });
    }
    ui.add_space(10.0);
    widgets::card(ui, &chrome, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new("Credentials").strong());
        // What is saved belongs to the credential store, so it is read from
        // the stored session, not from the draft.
        let saved: Vec<SecretKind> = dc
            .sessions
            .get(d.id)
            .map(|s| s.saved_secrets.iter().copied().collect())
            .unwrap_or_default();
        if saved.is_empty() {
            ui.label(format!("Current state: {}", d.credential.describe()));
        } else {
            let list: Vec<&str> = saved.iter().map(|k| k.label()).collect();
            ui.label(format!(
                "Saved in the credential store: {}",
                list.join(", ")
            ));
            if widgets::secondary_button(ui, "Forget saved passwords").clicked() {
                dc.actions.push(Action::ForgetSavedSecrets(vec![d.id]));
            }
        }
        ui.label(
            RichText::new(
                "Passwords and passphrases are asked for when connecting. Tick “Remember” in \
                 that prompt to save one in the credential store chosen in Settings › Security \
                 (never in the session file).",
            )
            .small()
            .color(chrome.text_secondary),
        );
        if d.credential == CredentialState::RequiresInput
            && widgets::button(ui, "Mark as reviewed").clicked()
        {
            d.credential = CredentialState::NotStored;
        }
    });
}

fn connection(ui: &mut Ui, ed: &mut SessionEditor, dc: &mut DialogCtx) {
    let chrome = dc.chrome;
    let candidates: Vec<(uuid::Uuid, String)> = dc
        .sessions
        .jump_host_candidates(ed.draft.id)
        .into_iter()
        .map(|s| (s.id, s.name.clone()))
        .collect();
    let d = &mut ed.draft;
    grid(ui, "ed_conn", |ui| {
        ui.label("Connect timeout");
        ui.add(
            egui::DragValue::new(&mut d.connect_timeout_secs)
                .range(1..=300)
                .suffix(" s"),
        );
        ui.end_row();
        if d.protocol.is_ssh_based() {
            ui.label("Keepalive interval");
            ui.add(
                egui::DragValue::new(&mut d.keepalive_secs)
                    .range(0..=3600)
                    .suffix(" s"),
            )
            .on_hover_text("0 disables keepalive");
            ui.end_row();
        }
        if d.protocol.needs_host() {
            ui.label("Proxy");
            egui::ComboBox::from_id_salt("ed_proxy")
                .selected_text(d.proxy.kind.label())
                .show_ui(ui, |ui| {
                    for k in [ProxyKind::None, ProxyKind::Socks5, ProxyKind::Http] {
                        ui.selectable_value(&mut d.proxy.kind, k, k.label());
                    }
                });
            ui.end_row();
            if d.proxy.kind != ProxyKind::None {
                ui.label("Proxy host");
                ui.add(egui::TextEdit::singleline(&mut d.proxy.host).desired_width(260.0));
                ui.end_row();
                ui.label("Proxy port");
                ui.add(egui::DragValue::new(&mut d.proxy.port).range(1..=65535));
                ui.end_row();
                ui.label("Proxy username");
                ui.add(egui::TextEdit::singleline(&mut d.proxy.username).desired_width(200.0));
                ui.end_row();
            }
        }
        if d.protocol.is_ssh_based() {
            ui.label("Jump host");
            let current = d
                .jump_host
                .and_then(|j| candidates.iter().find(|c| c.0 == j).map(|c| c.1.clone()))
                .unwrap_or_else(|| "None".into());
            egui::ComboBox::from_id_salt("ed_jump")
                .selected_text(current)
                .width(240.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut d.jump_host, None, "None");
                    for (id, name) in &candidates {
                        ui.selectable_value(&mut d.jump_host, Some(*id), name.as_str());
                    }
                });
            ui.end_row();
        }
    });
    if d.proxy.kind != ProxyKind::None && d.proxy.port == 0 {
        d.proxy.port = if d.proxy.kind == ProxyKind::Socks5 {
            1080
        } else {
            3128
        };
    }
    ui.add_space(8.0);
    ui.label(
        RichText::new(
            "SOCKS5 and HTTP CONNECT proxies apply to the first hop; a jump host is reached through its own settings.",
        )
        .small()
        .color(chrome.text_secondary),
    );
}

fn forwarding(ui: &mut Ui, ed: &mut SessionEditor, dc: &mut DialogCtx) {
    let chrome = dc.chrome;
    let rules = &mut ed.draft.forwards;
    ui.label(
        RichText::new(
            "Ports that are open while the session is connected. Changes also reach tabs that \
             are connected now.",
        )
        .color(chrome.text_secondary),
    );
    ui.add_space(8.0);
    let mut remove = None;
    let number = |ui: &mut Ui, v: &mut u16, hint: &str| {
        let mut text = if *v == 0 {
            String::new()
        } else {
            v.to_string()
        };
        let r = ui.add(
            egui::TextEdit::singleline(&mut text)
                .hint_text(hint)
                .desired_width(56.0),
        );
        if r.changed() {
            let digits: String = text.chars().filter(char::is_ascii_digit).collect();
            if digits.is_empty() {
                *v = 0;
            } else if let Ok(n) = digits.parse() {
                *v = n;
            }
        }
    };
    for (i, f) in rules.iter_mut().enumerate() {
        ui.push_id(i, |ui| {
            widgets::card(ui, &chrome, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.checkbox(&mut f.enabled, "")
                        .on_hover_text("Open this port");
                    egui::ComboBox::from_id_salt("kind")
                        .selected_text(f.kind.label())
                        .width(110.0)
                        .show_ui(ui, |ui| {
                            for k in ForwardKind::ALL {
                                ui.selectable_value(&mut f.kind, k, k.label())
                                    .on_hover_text(k.hint());
                            }
                        });
                    ui.add(
                        egui::TextEdit::singleline(&mut f.bind)
                            .hint_text("127.0.0.1")
                            .desired_width(90.0),
                    )
                    .on_hover_text(match f.kind {
                        ForwardKind::Remote => "Address on the server",
                        _ => "Address on this computer",
                    });
                    ui.label(":");
                    number(ui, &mut f.listen_port, "port");
                    if f.kind != ForwardKind::Dynamic {
                        ui.label("→");
                        ui.add(
                            egui::TextEdit::singleline(&mut f.host)
                                .hint_text("host")
                                .desired_width(130.0),
                        )
                        .on_hover_text(match f.kind {
                            ForwardKind::Remote => "Destination, as seen from this computer",
                            _ => "Destination, as seen from the server",
                        });
                        ui.label(":");
                        number(ui, &mut f.port, "port");
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let bin = super::icons::Icon::Trash;
                        if super::icons::icon_button(ui, &chrome, bin, "Remove").clicked() {
                            remove = Some(i);
                        }
                    });
                });
                ui.label(widgets::meta(f.kind.hint(), &chrome));
                if f.is_exposed() {
                    let who = match f.kind {
                        ForwardKind::Remote => "Other computers that reach the server can use this port, if the server allows it.",
                        _ => "Other computers on your network can use this port.",
                    };
                    ui.label(RichText::new(who).small().color(chrome.warn));
                }
            });
        });
        ui.add_space(6.0);
    }
    if let Some(i) = remove {
        rules.remove(i);
    }
    ui.horizontal(|ui| {
        for k in ForwardKind::ALL {
            let label = format!("Add {}", k.label().to_lowercase().replace("socks", "SOCKS"));
            if widgets::secondary_button(ui, &label)
                .on_hover_text(k.hint())
                .clicked()
            {
                rules.push(PortForward {
                    kind: k,
                    listen_port: if k == ForwardKind::Dynamic { 1080 } else { 0 },
                    ..Default::default()
                });
            }
        }
    });
}

fn terminal(ui: &mut Ui, ed: &mut SessionEditor, dc: &mut DialogCtx) {
    let chrome = dc.chrome;
    let global_font = dc.settings.terminal.font_family.clone();
    let global_size = dc.settings.terminal.font_size;
    let themes: Vec<(String, String)> = dc
        .themes
        .all()
        .map(|t| (t.id.clone(), t.name.clone()))
        .collect();
    let global_name = dc
        .themes
        .get_or_default(
            dc.settings
                .terminal
                .global_theme(dc.settings.appearance.mode),
        )
        .name
        .clone();
    let d = &mut ed.draft;
    grid(ui, "ed_term", |ui| {
        if d.protocol != Protocol::LocalShell && !d.protocol.is_ftp_based() {
            ui.label("Terminal type");
            egui::ComboBox::from_id_salt("ed_termtype")
                .selected_text(d.terminal_type.clone())
                .show_ui(ui, |ui| {
                    for t in TERMINAL_TYPES {
                        ui.selectable_value(&mut d.terminal_type, (*t).to_string(), *t);
                    }
                });
            ui.end_row();
            ui.label("Lost connection");
            let label = |v: Option<bool>| match v {
                None => "As in Settings › SSH",
                Some(true) => "Come back to the same shell (tmux)",
                Some(false) => "Start a new shell",
            };
            egui::ComboBox::from_id_salt("ed_resume")
                .selected_text(label(d.resume_shell))
                .width(260.0)
                .show_ui(ui, |ui| {
                    for v in [None, Some(true), Some(false)] {
                        ui.selectable_value(&mut d.resume_shell, v, label(v));
                    }
                })
                .response
                .on_hover_text("The same shell needs tmux on the server");
            ui.end_row();
            ui.label("Startup command");
            ui.add(
                egui::TextEdit::singleline(&mut d.startup_command)
                    .hint_text("runs after login, e.g. cd /var/www && ls")
                    .desired_width(360.0),
            );
            ui.end_row();
        }
        if d.protocol.needs_host() {
            ui.label("Remote directory");
            ui.add(
                egui::TextEdit::singleline(&mut d.remote_directory)
                    .hint_text("initial SFTP/FTP directory, e.g. /var/www")
                    .desired_width(360.0),
            );
            ui.end_row();
        }
        ui.label("Local directory");
        ui.horizontal(|ui| {
            let label = d
                .local_directory
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "Default".into());
            ui.add(egui::Label::new(label).truncate());
            if widgets::button(ui, "Choose…").clicked() {
                dc.actions
                    .push(Action::ChoosePath(PathTarget::SessionLocalDir));
            }
            if d.local_directory.is_some() && widgets::button(ui, "Reset").clicked() {
                d.local_directory = None;
            }
        });
        ui.end_row();
        ui.label("Terminal theme");
        let selected = d
            .theme
            .as_ref()
            .and_then(|id| themes.iter().find(|t| &t.0 == id).map(|t| t.1.clone()))
            .unwrap_or_else(|| format!("Use default ({global_name})"));
        egui::ComboBox::from_id_salt("ed_theme")
            .selected_text(selected)
            .width(240.0)
            .height(360.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut d.theme, None, format!("Use default ({global_name})"));
                for (id, name) in &themes {
                    ui.selectable_value(&mut d.theme, Some(id.clone()), name.as_str());
                }
            });
        ui.end_row();
        ui.label("Terminal font");
        let font_default = format!("Use default ({})", super::fonts::font_label(&global_font));
        let font_text = d
            .font_family
            .as_deref()
            .map(super::fonts::font_label)
            .unwrap_or_else(|| font_default.clone());
        egui::ComboBox::from_id_salt("ed_font")
            .selected_text(font_text)
            .width(240.0)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(d.font_family.is_none(), &font_default)
                    .clicked()
                {
                    d.font_family = None;
                }
                let current = d.font_family.clone().unwrap_or_default();
                let mut hover = None;
                if let Some(f) = super::font_picker::font_list(ui, &chrome, &current, &mut hover) {
                    d.font_family = Some(f);
                }
            });
        ui.end_row();
        ui.label("Font size");
        ui.horizontal(|ui| {
            let mut own = d.font_size.is_some();
            if ui.checkbox(&mut own, "Own size").changed() {
                d.font_size = own.then_some(global_size);
            }
            if let Some(s) = d.font_size.as_mut() {
                ui.add(
                    egui::DragValue::new(s)
                        .range(MIN_FONT_SIZE..=MAX_FONT_SIZE)
                        .speed(0.25)
                        .suffix(" pt"),
                );
            } else {
                ui.label(
                    RichText::new(format!("Default ({global_size:.1})")).color(chrome.text_muted),
                );
            }
        });
        ui.end_row();
    });
}

fn notes(ui: &mut Ui, ed: &mut SessionEditor) {
    grid(ui, "ed_notes", |ui| {
        ui.label("Tags");
        ui.add(
            egui::TextEdit::singleline(&mut ed.tags_text)
                .hint_text("comma separated, e.g. nginx, eu-west")
                .desired_width(360.0),
        );
        ui.end_row();
    });
    ui.add_space(6.0);
    ui.label("Notes");
    ui.add(
        egui::TextEdit::multiline(&mut ed.draft.notes)
            .desired_rows(8)
            .desired_width(f32::INFINITY),
    );
}
