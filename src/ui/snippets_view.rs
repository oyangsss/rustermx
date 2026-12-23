//! Snippets: the window that manages them, the question for placeholder
//! values, and sending one to the active terminal.

use super::icons::{self, Icon};
use super::tokens::Tokens;
use super::{style, widgets};
use crate::app::RustermXApp;
use crate::core::event::Level;
use crate::core::snippets::{Snippet, SnippetStore, Variable};
use crate::terminal::session::ConnState;
use eframe::egui::{self, Id, RichText};
use uuid::Uuid;

/// The snippets window.
#[derive(Default)]
pub struct Manager {
    /// The snippet being edited; the list is shown otherwise.
    draft: Option<Snippet>,
    error: Option<&'static str>,
    /// Asked to delete this one.
    deleting: Option<Uuid>,
    focused: bool,
    search: String,
}

impl Manager {
    /// Opens the editor with a new snippet for `command`.
    pub fn with_command(command: String) -> Self {
        Self {
            draft: Some(Snippet {
                command,
                ..Default::default()
            }),
            ..Default::default()
        }
    }
}

/// Values for the placeholders of a snippet about to be sent.
pub struct Fill {
    snippet: Snippet,
    values: Vec<Variable>,
    focused: bool,
}

enum Pick {
    Send(Uuid),
    Edit(Snippet),
    Save(Snippet),
    Delete(Uuid),
    Back,
}

impl RustermXApp {
    /// Is there a terminal a snippet can be sent to?
    pub fn snippet_target(&self) -> Option<u64> {
        let id = self.workspace.active_id()?;
        let files_only = self.workspace.get(id).is_some_and(|t| match t.kind {
            crate::core::workspace::TabKind::Session(s) => self.sessions.get(s).is_some_and(|s| {
                s.protocol == crate::core::session::Protocol::Sftp || s.protocol.is_ftp_based()
            }),
            _ => false,
        });
        let open = self
            .terminals
            .get(&id)
            .is_some_and(|t| t.state == ConnState::Connected);
        (open && !files_only).then_some(id)
    }

    /// Sends a snippet to the active terminal, asking for its values first.
    pub fn use_snippet(&mut self, id: Uuid) {
        let Some(s) = self.snippets.get(id).cloned() else {
            return;
        };
        if self.snippet_target().is_none() {
            self.notify(
                Level::Info,
                "Open a connected terminal first; the snippet is sent to the active tab.",
            );
            return;
        }
        let values = s.variables();
        if values.is_empty() {
            self.send_snippet(&s, &[]);
        } else {
            self.view.snippet_fill = Some(Fill {
                snippet: s,
                values,
                focused: false,
            });
        }
    }

    fn send_snippet(&mut self, s: &Snippet, values: &[Variable]) {
        let Some(tab) = self.snippet_target() else {
            self.notify(Level::Warning, "The terminal is no longer connected.");
            return;
        };
        let text = s.fill(values);
        // The user wrote it, so there is no question about its line count.
        let sent = self.paste_now(tab, &text);
        if let Some(t) = self.terminals.get_mut(&tab) {
            if sent && s.run {
                t.write(&b"\r"[..]);
            }
            t.focus_requested = true;
        }
    }
}

pub fn show(ctx: &egui::Context, app: &mut RustermXApp) {
    fill_dialog(ctx, app);
    manager(ctx, app);
}

fn fill_dialog(ctx: &egui::Context, app: &mut RustermXApp) {
    let t = app.chrome;
    let Some(f) = app.view.snippet_fill.as_mut() else {
        return;
    };
    let mut done = None;
    let modal = egui::Modal::new(Id::unique("snippet_fill"))
        .frame(widgets::dialog_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width(460.0);
            ui.label(RichText::new(&f.snippet.name).font(style::font_title(ui)));
            ui.add_space(8.0);
            let mut enter = false;
            egui::Grid::new("snippet_values")
                .num_columns(2)
                .spacing([16.0, 10.0])
                .show(ui, |ui| {
                    for (i, v) in f.values.iter_mut().enumerate() {
                        ui.label(&v.name);
                        let r =
                            ui.add(egui::TextEdit::singleline(&mut v.value).desired_width(300.0));
                        if i == 0 && !f.focused {
                            f.focused = true;
                            r.request_focus();
                        }
                        enter |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        ui.end_row();
                    }
                });
            ui.add_space(8.0);
            command_preview(ui, &t, &f.snippet.fill(&f.values), 6);
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let label = if f.snippet.run { "Run" } else { "Insert" };
                if widgets::primary_button(ui, &t, label).clicked() || enter {
                    done = Some(true);
                }
                if widgets::secondary_button(ui, "Cancel").clicked() {
                    done = Some(false);
                }
            });
        });
    if modal.should_close() {
        done = Some(false);
    }
    if let Some(send) = done {
        if let Some(f) = app.view.snippet_fill.take() {
            if send {
                app.send_snippet(&f.snippet, &f.values);
            }
        }
    }
}

fn command_preview(ui: &mut egui::Ui, t: &Tokens, text: &str, max: usize) {
    egui::Frame::NONE
        .fill(t.bg_input)
        .corner_radius(super::tokens::radius::CONTROL)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 2.0;
            for l in text.lines().take(max) {
                ui.add(egui::Label::new(RichText::new(l).monospace()).truncate());
            }
            let more = text.lines().count().saturating_sub(max);
            if more > 0 {
                ui.label(widgets::meta(format!("… and {more} more line(s)"), t));
            }
        });
}

fn manager(ctx: &egui::Context, app: &mut RustermXApp) {
    let t = app.chrome;
    let can_send = app.snippet_target().is_some();
    let store = &app.snippets;
    let Some(m) = app.view.snippets.as_mut() else {
        return;
    };
    let mut pick = None;
    let modal = egui::Modal::new(Id::unique("snippets"))
        .frame(widgets::dialog_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width(600.0);
            if m.draft.is_some() {
                editor(ui, &t, m, store, &mut pick);
            } else {
                list(ui, &t, m, store, can_send, &mut pick);
            }
        });
    let mut close = modal.should_close();
    match pick {
        Some(Pick::Send(id)) => {
            app.view.snippets = None;
            app.use_snippet(id);
            return;
        }
        Some(Pick::Edit(s)) => {
            *m = Manager {
                draft: Some(s),
                search: std::mem::take(&mut m.search),
                ..Default::default()
            }
        }
        Some(Pick::Save(s)) => match s.problem() {
            Some(e) => m.error = Some(e),
            None => {
                app.snippets.save(s);
                m.draft = None;
            }
        },
        Some(Pick::Delete(id)) => {
            app.snippets.remove(id);
            m.deleting = None;
        }
        Some(Pick::Back) => {
            // Esc or Cancel in the editor of an empty list ends it.
            close = store.all().is_empty();
            m.draft = None;
        }
        None => {}
    }
    if close {
        app.view.snippets = None;
        if let Some(t) = app
            .workspace
            .active_id()
            .and_then(|id| app.terminals.get_mut(&id))
        {
            t.focus_requested = true;
        }
    }
}

fn list(
    ui: &mut egui::Ui,
    t: &Tokens,
    m: &mut Manager,
    store: &SnippetStore,
    can_send: bool,
    pick: &mut Option<Pick>,
) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("Snippets").font(style::font_title(ui)));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if widgets::primary_button(ui, t, "New snippet").clicked() {
                *pick = Some(Pick::Edit(Snippet::default()));
            }
        });
    });
    ui.label(widgets::meta(
        super::keys::shown("Commands you use often. Also in the command palette (Ctrl+K) and a terminal's right-click menu."),
        t,
    ));
    ui.add_space(8.0);
    if store.all().is_empty() {
        ui.label(RichText::new("No snippets yet.").color(t.text_secondary));
        ui.add_space(8.0);
        return;
    }
    if store.all().len() > 8 {
        widgets::flat_input(
            ui,
            t,
            &mut m.search,
            "Filter snippets",
            Some(Icon::Search),
            "snippet_search",
        );
        ui.add_space(6.0);
    }
    let q = m.search.trim().to_lowercase();
    egui::ScrollArea::vertical()
        .max_height(380.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for s in store.all() {
                if !q.is_empty()
                    && !s.name.to_lowercase().contains(&q)
                    && !s.command.to_lowercase().contains(&q)
                {
                    continue;
                }
                ui.push_id(s.id, |ui| {
                    row(ui, t, m, s, can_send, pick);
                });
            }
        });
}

fn row(
    ui: &mut egui::Ui,
    t: &Tokens,
    m: &mut Manager,
    s: &Snippet,
    can_send: bool,
    pick: &mut Option<Pick>,
) {
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if m.deleting == Some(s.id) {
                if widgets::secondary_button(ui, "Keep").clicked() {
                    m.deleting = None;
                }
                if widgets::danger_button(ui, t, "Delete").clicked() {
                    *pick = Some(Pick::Delete(s.id));
                }
            } else {
                if icons::icon_button(ui, t, Icon::Trash, "Delete").clicked() {
                    m.deleting = Some(s.id);
                }
                if icons::icon_button(ui, t, Icon::Pencil, "Edit").clicked() {
                    *pick = Some(Pick::Edit(s.clone()));
                }
                ui.add_enabled_ui(can_send, |ui| {
                    let hint = if s.run {
                        "Run in the active terminal"
                    } else {
                        "Insert in the active terminal"
                    };
                    if icons::icon_button(ui, t, Icon::Play, hint).clicked() {
                        *pick = Some(Pick::Send(s.id));
                    }
                });
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.add(egui::Label::new(&s.name).truncate());
                    let first = s.command.lines().next().unwrap_or_default();
                    ui.add(egui::Label::new(widgets::mono(first, t).small()).truncate());
                });
            });
        });
    });
    ui.add_space(4.0);
}

fn editor(
    ui: &mut egui::Ui,
    t: &Tokens,
    m: &mut Manager,
    store: &SnippetStore,
    pick: &mut Option<Pick>,
) {
    let Some(d) = m.draft.as_mut() else { return };
    let title = if store.get(d.id).is_some() {
        "Edit snippet"
    } else {
        "New snippet"
    };
    ui.label(RichText::new(title).font(style::font_title(ui)));
    ui.add_space(8.0);
    ui.label("Name");
    let r = ui.add(
        egui::TextEdit::singleline(&mut d.name)
            .hint_text("e.g. Restart a service")
            .desired_width(f32::INFINITY),
    );
    if !m.focused {
        m.focused = true;
        r.request_focus();
    }
    ui.add_space(6.0);
    ui.label("Command");
    ui.add(
        egui::TextEdit::multiline(&mut d.command)
            .font(egui::TextStyle::Monospace)
            .hint_text("sudo systemctl restart {{service=nginx}}")
            .desired_rows(5)
            .desired_width(f32::INFINITY),
    );
    ui.add_space(4.0);
    ui.checkbox(&mut d.run, "Press Enter after the text");
    if !d.run && d.command.trim_end().contains('\n') {
        ui.label(
            RichText::new(
                "Shells without bracketed paste run each line but the last as it arrives.",
            )
            .small()
            .color(t.warn),
        );
    }
    ui.add_space(4.0);
    ui.label(widgets::meta(
        "{{name}} asks for a value before sending, {{name=value}} suggests one.",
        t,
    ));
    ui.label(widgets::meta(
        "Snippets are stored as plain text: do not put passwords in them.",
        t,
    ));
    if let Some(e) = m.error {
        ui.label(RichText::new(e).color(t.err));
    }
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        if widgets::primary_button(ui, t, "Save").clicked() {
            *pick = Some(Pick::Save(d.clone()));
        }
        if widgets::secondary_button(ui, "Cancel").clicked() {
            *pick = Some(Pick::Back);
        }
    });
}
