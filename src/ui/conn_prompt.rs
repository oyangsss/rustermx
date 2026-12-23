//! Modal for questions a connection asks while it is being set up: trust an
//! unknown host key, enter a password / passphrase, answer
//! keyboard-interactive prompts.
//!
//! Typed secrets live in `Zeroizing` buffers and are wiped as soon as the
//! answer is sent (or the prompt disappears).

use super::tokens::Tokens;
use super::widgets;
use crate::app::RustermXApp;
use crate::core::workspace::TabKind;
use crate::terminal::session::{PromptAnswer, PromptKind};
use eframe::egui::{self, Id, Key, RichText, Ui};
use zeroize::Zeroizing;

enum Reply {
    None,
    Answer(PromptAnswer),
}

fn tab_label(app: &RustermXApp, tab_id: u64) -> String {
    match app
        .workspace
        .tabs()
        .iter()
        .find(|t| t.id == tab_id)
        .map(|t| &t.kind)
    {
        Some(TabKind::Session(id)) => app
            .sessions
            .get(*id)
            .map(|s| s.name.clone())
            .unwrap_or_default(),
        Some(TabKind::LocalShell) => "Local shell".into(),
        _ => String::new(),
    }
}

pub fn show(ctx: &egui::Context, app: &mut RustermXApp) {
    let has_prompt = |id: &u64| app.terminals.get(id).is_some_and(|s| !s.prompts.is_empty());
    let active = app.workspace.active().map(|t| t.id).filter(has_prompt);
    let tab_id = active.or_else(|| {
        let mut ids: Vec<u64> = app.terminals.keys().copied().filter(has_prompt).collect();
        ids.sort_unstable();
        ids.first().copied()
    });
    let Some(tab_id) = tab_id else {
        app.view.prompt_inputs.clear();
        app.view.prompt_remember = None;
        return;
    };
    let label = tab_label(app, tab_id);
    let Some(kind) = app
        .terminals
        .get(&tab_id)
        .and_then(|s| s.prompts.front())
        .map(|p| p.kind.clone())
    else {
        return;
    };
    let chrome = app.chrome;
    let store_name = match app.credentials.status(app.settings.security.credentials) {
        crate::security::StoreStatus::Ready(n) => n,
        _ => "the credential store",
    };
    let remember_state = &mut app.view.prompt_remember;
    let inputs = &mut app.view.prompt_inputs;
    let fields = match &kind {
        PromptKind::HostKey { .. } => 0,
        PromptKind::Secret { .. } => 1,
        PromptKind::KeyboardInteractive { prompts, .. } => prompts.len(),
    };
    if inputs.len() != fields {
        inputs.clear();
        inputs.resize_with(fields, || Zeroizing::new(String::new()));
    }

    let mut reply = Reply::None;
    let modal = egui::Modal::new(Id::unique(("conn_prompt", tab_id)))
        .frame(widgets::dialog_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width(480.0);
            if !label.is_empty() {
                ui.label(RichText::new(&label).small().color(chrome.text_secondary));
            }
            match &kind {
                PromptKind::HostKey {
                    host,
                    port,
                    algorithm,
                    fingerprint,
                    other_known,
                } => {
                    let key = (algorithm.as_str(), fingerprint.as_str());
                    reply = host_key(ui, &chrome, host, *port, key, *other_known);
                }
                PromptKind::Secret {
                    title,
                    message,
                    retry,
                    remember,
                } => {
                    ui.label(RichText::new(title).heading().strong());
                    ui.add_space(6.0);
                    ui.label(message);
                    if *retry {
                        ui.label(
                            RichText::new("That was not accepted. Try again.").color(chrome.err),
                        );
                    }
                    ui.add_space(8.0);
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut *inputs[0])
                            .password(true)
                            .desired_width(f32::INFINITY),
                    );
                    // Read Enter before re-focusing: `lost_focus` is evaluated live.
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if !enter && !ui.ctx().memory(|m| m.focused().is_some()) {
                        r.request_focus();
                    }
                    match remember {
                        Some(default) => {
                            let ticked = remember_state.get_or_insert(*default);
                            ui.checkbox(ticked, format!("Remember in {store_name}"));
                        }
                        None => {
                            ui.label(
                                RichText::new("Used for this connection only; not saved to disk.")
                                    .small()
                                    .color(chrome.text_secondary),
                            );
                        }
                    }
                    reply = submit_buttons(ui, &chrome, enter, inputs);
                    if remember.is_some() {
                        if let Reply::Answer(PromptAnswer::Values(v)) = &mut reply {
                            let value = v.pop().unwrap_or_default();
                            reply = Reply::Answer(PromptAnswer::Secret {
                                value,
                                remember: remember_state.unwrap_or(false),
                            });
                        }
                    }
                }
                PromptKind::KeyboardInteractive {
                    title,
                    instructions,
                    prompts,
                } => {
                    ui.label(RichText::new(title).heading().strong());
                    if !instructions.trim().is_empty() {
                        ui.add_space(4.0);
                        ui.label(instructions.trim());
                    }
                    ui.add_space(8.0);
                    let mut enter = false;
                    for (i, (question, echo)) in prompts.iter().enumerate() {
                        ui.label(question.trim());
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut *inputs[i])
                                .password(!echo)
                                .desired_width(f32::INFINITY),
                        );
                        enter |= r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        if i == 0 && !enter && !ui.ctx().memory(|m| m.focused().is_some()) {
                            r.request_focus();
                        }
                    }
                    reply = submit_buttons(ui, &chrome, enter, inputs);
                }
            }
        });
    if modal.should_close() && matches!(reply, Reply::None) {
        reply = Reply::Answer(PromptAnswer::Cancel);
    }
    if let Reply::Answer(answer) = reply {
        if let Some(sess) = app.terminals.get_mut(&tab_id) {
            if let Some(p) = sess.prompts.pop_front() {
                p.answer(answer);
            }
            sess.focus_requested = true;
        }
        app.view.prompt_remember = None;
        app.view.prompt_inputs.clear();
    }
}

fn submit_buttons(
    ui: &mut Ui,
    chrome: &Tokens,
    enter: bool,
    inputs: &mut [Zeroizing<String>],
) -> Reply {
    let mut reply = Reply::None;
    ui.add_space(10.0);
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if widgets::primary_button(ui, chrome, "Continue").clicked() || enter {
            let values = inputs
                .iter_mut()
                .map(|s| Zeroizing::new(std::mem::take(&mut **s)))
                .collect();
            reply = Reply::Answer(PromptAnswer::Values(values));
        }
        if widgets::secondary_button(ui, "Cancel").clicked() {
            reply = Reply::Answer(PromptAnswer::Cancel);
        }
    });
    reply
}

fn host_key(
    ui: &mut Ui,
    chrome: &Tokens,
    host: &str,
    port: u16,
    (algorithm, fingerprint): (&str, &str),
    other_known: bool,
) -> Reply {
    let mut reply = Reply::None;
    ui.label(
        RichText::new(if other_known {
            "Unexpected host key"
        } else {
            "Unknown host"
        })
        .heading()
        .strong(),
    );
    ui.add_space(6.0);
    let target = if port == 22 {
        host.to_string()
    } else {
        format!("{host}:{port}")
    };
    if other_known {
        let text = format!(
            "{target} is known by another key, but did not present it and offers this one \
             instead. The server may have been set up again, or someone may be intercepting the \
             connection. If in doubt, cancel and ask its administrator."
        );
        ui.label(RichText::new(text).color(chrome.err));
    } else {
        ui.label(format!(
            "RustermX has not connected to {target} before, so it cannot confirm the server is \
             genuine."
        ));
    }
    ui.add_space(8.0);
    widgets::card(ui, chrome, |ui| {
        ui.set_width(ui.available_width());
        ui.label(
            RichText::new(algorithm)
                .small()
                .color(chrome.text_secondary),
        );
        ui.add(egui::Label::new(RichText::new(fingerprint).monospace()).selectable(true));
    });
    ui.add_space(6.0);
    ui.label(
        RichText::new(
            "Continue only if this fingerprint matches the one published by the server's \
             administrator.",
        )
        .color(chrome.warn),
    );
    ui.add_space(10.0);
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if widgets::primary_button(ui, chrome, "Trust and connect")
            .on_hover_text("Saves the key to RustermX's known_hosts")
            .clicked()
        {
            reply = Reply::Answer(PromptAnswer::TrustAndSave);
        }
        if widgets::secondary_button(ui, "Connect once")
            .on_hover_text("Trust the key for this connection only")
            .clicked()
        {
            reply = Reply::Answer(PromptAnswer::TrustOnce);
        }
        if widgets::secondary_button(ui, "Cancel").clicked() {
            reply = Reply::Answer(PromptAnswer::Cancel);
        }
    });
    reply
}
