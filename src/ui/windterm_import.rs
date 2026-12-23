//! Import preview (WindTerm, MobaXterm, Termius and `~/.ssh/config`): counts, sessions by group with checkboxes,
//! per-record problems and in-place editing of fields that could not be
//! mapped. Nothing is saved until the user presses Import.

use super::tokens::Tokens;
use super::widgets;
use crate::core::session::{group_leaf, Protocol};
use crate::session::importers::windterm::{ImportItem, WindTermImport};
use crate::session::manager::SessionStore;
use eframe::egui::{self, Color32, Id, RichText, Ui};

pub struct WindTermPreview {
    pub import: WindTermImport,
    /// Index of the record whose fields are open for editing.
    pub editing: Option<usize>,
    title: &'static str,
    note: &'static str,
}

impl WindTermPreview {
    pub fn new(import: WindTermImport) -> Self {
        Self {
            import,
            editing: None,
            title: "WindTerm Import Preview",
            note: "Passwords and WindTerm saved logins are never imported. Those sessions are \
                 marked \"credentials required\" and ask for them on first connect.",
        }
    }

    pub fn mobaxterm(import: WindTermImport) -> Self {
        Self {
            title: "MobaXterm import preview",
            note: "Passwords saved in MobaXterm are not imported; RustermX asks for them on first \
                 connect. The file is only read, never changed.",
            ..Self::new(import)
        }
    }

    pub fn termius(import: WindTermImport) -> Self {
        Self {
            title: "Termius import preview",
            note:
                "Passwords in the file are not imported; RustermX asks for them on first connect. \
                 Delete the CSV file afterwards if it contains passwords.",
            ..Self::new(import)
        }
    }

    pub fn ssh_config(import: WindTermImport) -> Self {
        Self {
            title: "SSH config import preview",
            note: "The configuration file is only read, never changed. Key files are used from \
                 where they are; later changes to the file are not followed.",
            ..Self::new(import)
        }
    }
}

pub enum PreviewResult {
    Open,
    Cancel,
    Import,
}

pub fn show(
    ctx: &egui::Context,
    chrome: &Tokens,
    store: &SessionStore,
    p: &mut WindTermPreview,
) -> PreviewResult {
    let mut result = PreviewResult::Open;
    let mut changed = false;
    let modal = egui::Modal::new(Id::unique("windterm_import"))
        .frame(widgets::dialog_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width(720.0);
            ui.label(RichText::new(p.title).heading().strong());
            for f in &p.import.files {
                ui.label(
                    RichText::new(f.display().to_string())
                        .color(chrome.text_secondary)
                        .small(),
                );
            }
            ui.add_space(8.0);

            let s = p.import.summary();
            egui::Grid::new("windterm_summary")
                .num_columns(2)
                .spacing([16.0, 3.0])
                .show(ui, |ui| {
                    widgets::kv(ui, chrome, "Total sessions detected", s.total.to_string());
                    widgets::kv(ui, chrome, "Supported sessions", s.supported.to_string());
                    widgets::kv(
                        ui,
                        chrome,
                        "Sessions requiring review",
                        s.review.to_string(),
                    );
                    widgets::kv(ui, chrome, "Duplicate sessions", s.duplicates.to_string());
                    widgets::kv(ui, chrome, "Unsupported records", s.unsupported.to_string());
                    if s.need_credentials > 0 {
                        widgets::kv(
                            ui,
                            chrome,
                            "Saved logins not migrated",
                            s.need_credentials.to_string(),
                        );
                    }
                });
            ui.add_space(4.0);
            ui.label(RichText::new(p.note).color(chrome.text_secondary).small());
            for w in &p.import.warnings {
                ui.label(RichText::new(w.to_string()).color(chrome.warn));
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if widgets::small_button(ui, "Select all").clicked() {
                    for it in &mut p.import.items {
                        it.selected = it.importable() && !it.is_duplicate();
                    }
                }
                if widgets::small_button(ui, "Select none").clicked() {
                    for it in &mut p.import.items {
                        it.selected = false;
                    }
                }
                ui.label(
                    RichText::new("Duplicates are not selected; tick one to import a copy.")
                        .color(chrome.text_secondary)
                        .small(),
                );
            });
            ui.separator();

            egui::ScrollArea::vertical()
                .id_salt("windterm_list")
                .max_height(360.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for group in p.import.groups() {
                        changed |= group_block(ui, chrome, p, &group);
                    }
                });
            ui.separator();

            let selected = p.import.summary().selected;
            ui.add_space(6.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = format!("Import {selected} session(s)");
                let ok = widgets::add_button_enabled(
                    ui,
                    selected > 0,
                    egui::Button::new(RichText::new(label).color(chrome.on_accent))
                        .fill(chrome.accent),
                );
                if ok.clicked() {
                    result = PreviewResult::Import;
                }
                if widgets::secondary_button(ui, "Cancel").clicked() {
                    result = PreviewResult::Cancel;
                }
            });
        });
    if changed {
        p.import.refresh_duplicates(store);
    }
    if modal.should_close() && matches!(result, PreviewResult::Open) {
        result = PreviewResult::Cancel;
    }
    result
}

/// One group: a checkbox for the group and its sessions below. Returns
/// `true` if a record was edited.
fn group_block(ui: &mut Ui, chrome: &Tokens, p: &mut WindTermPreview, group: &str) -> bool {
    let indices: Vec<usize> = p
        .import
        .items
        .iter()
        .enumerate()
        .filter(|(_, it)| it.session.group == group)
        .map(|(i, _)| i)
        .collect();
    let wanted: Vec<usize> = indices
        .iter()
        .copied()
        .filter(|i| {
            let it = &p.import.items[*i];
            it.importable() && !it.is_duplicate()
        })
        .collect();
    let mut all = !wanted.is_empty() && wanted.iter().all(|i| p.import.items[*i].selected);
    let title = if group.is_empty() {
        "(no group)".to_string()
    } else {
        group.to_string()
    };
    ui.horizontal(|ui| {
        let r = ui.add_enabled(
            !wanted.is_empty(),
            egui::Checkbox::new(&mut all, RichText::new(title.to_string()).strong()),
        );
        if r.clicked() {
            for &i in &indices {
                let it = &mut p.import.items[i];
                it.selected = all && wanted.contains(&i);
            }
        }
        if !group.is_empty() && group_leaf(group) != group {
            ui.label(
                RichText::new(group_leaf(group))
                    .color(chrome.text_secondary)
                    .small(),
            );
        }
        ui.label(
            RichText::new(format!("{} session(s)", indices.len()))
                .color(chrome.text_secondary)
                .small(),
        );
    });
    let mut changed = false;
    for i in indices {
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            ui.vertical(|ui| changed |= item_row(ui, chrome, p, i));
        });
    }
    ui.add_space(4.0);
    changed
}

fn chip(ui: &mut Ui, text: &str, color: Color32) {
    ui.label(RichText::new(text).small().color(color));
}

fn item_row(ui: &mut Ui, chrome: &Tokens, p: &mut WindTermPreview, i: usize) -> bool {
    let editing = p.editing == Some(i);
    let it = &mut p.import.items[i];
    let importable = it.importable();
    let mut toggle_edit = false;
    ui.horizontal(|ui| {
        ui.add_enabled(importable, egui::Checkbox::without_text(&mut it.selected));
        widgets::protocol_badge(ui, it.session.protocol);
        ui.label(&it.session.name);
        ui.label(
            RichText::new(it.session.endpoint())
                .color(chrome.text_secondary)
                .small(),
        );
        if it.unsupported.is_some() {
            let name = if it.source_protocol.is_empty() {
                "no protocol"
            } else {
                it.source_protocol.as_str()
            };
            chip(ui, &format!("unsupported: {name}"), chrome.err);
        } else if it.needs_review() {
            chip(ui, "review", chrome.warn);
        }
        if it.duplicate_of.is_some() {
            chip(ui, "already saved", chrome.warn);
        } else if it.duplicate_in_file {
            chip(ui, "duplicate in file", chrome.warn);
        }
        if it.credentials_dropped && it.unsupported.is_none() {
            chip(ui, "credentials required", chrome.text_secondary);
        }
        if !it.session.forwards.is_empty() {
            let n = it.session.forwards.len();
            chip(
                ui,
                &format!("{n} port forwarding(s)"),
                chrome.text_secondary,
            );
        }
        if it.session.jump_host.is_some() {
            chip(ui, "via jump host", chrome.text_secondary);
        }
        if ui
            .small_button(if editing { "Done" } else { "Edit" })
            .clicked()
        {
            toggle_edit = true;
        }
    });
    let notes: Vec<String> = it
        .unsupported
        .iter()
        .cloned()
        .chain(it.errors())
        .chain(if it.edited {
            Vec::new()
        } else {
            it.review.clone()
        })
        .collect();
    for n in notes {
        ui.label(RichText::new(format!("  {n}")).small().color(chrome.warn));
    }
    let mut changed = false;
    if editing {
        changed = edit_fields(ui, it);
    }
    if toggle_edit {
        p.editing = if editing { None } else { Some(i) };
    }
    changed
}

fn edit_fields(ui: &mut Ui, it: &mut ImportItem) -> bool {
    let mut changed = false;
    egui::Frame::group(ui.style()).show(ui, |ui| {
        egui::Grid::new(("windterm_edit", it.session.id))
            .num_columns(2)
            .spacing([12.0, 4.0])
            .show(ui, |ui| {
                ui.label("Name");
                changed |= ui.text_edit_singleline(&mut it.session.name).changed();
                ui.end_row();

                ui.label("Protocol");
                let mut proto = it.session.protocol;
                let shown = if it.unsupported.is_some() {
                    format!("{} (choose)", it.source_protocol)
                } else {
                    proto.label().to_string()
                };
                egui::ComboBox::from_id_salt(("windterm_proto", it.session.id))
                    .selected_text(shown)
                    .show_ui(ui, |ui| {
                        for p in Protocol::ALL {
                            ui.selectable_value(&mut proto, p, p.label());
                        }
                    });
                if proto != it.session.protocol
                    || (it.unsupported.is_some() && proto != Protocol::Ssh)
                {
                    it.set_protocol(proto);
                    changed = true;
                }
                if it.unsupported.is_some() && widgets::small_button(ui, "Use SSH").clicked() {
                    it.set_protocol(Protocol::Ssh);
                    changed = true;
                }
                ui.end_row();

                if it.session.protocol.needs_host() {
                    ui.label("Host");
                    changed |= ui.text_edit_singleline(&mut it.session.host).changed();
                    ui.end_row();
                    ui.label("Port");
                    changed |= ui
                        .add(egui::DragValue::new(&mut it.session.port).range(1..=65535))
                        .changed();
                    ui.end_row();
                    ui.label("Username");
                    changed |= ui.text_edit_singleline(&mut it.session.username).changed();
                    ui.end_row();
                }
                ui.label("Group");
                if ui.text_edit_singleline(&mut it.session.group).changed() {
                    changed = true;
                }
                ui.end_row();
            });
    });
    if changed {
        it.edited = true;
    }
    changed
}
