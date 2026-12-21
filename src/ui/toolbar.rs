//! Top toolbar: new connections, tabs, split, theme picker.

use super::actions::Action;
use super::widgets;
use crate::app::NexTermApp;
use crate::core::session::Protocol;
use crate::core::workspace::SplitDir;
use eframe::egui::{self, Align, Layout, RichText};

pub fn show(ui: &mut egui::Ui, app: &mut NexTermApp, modal: bool) {
    let chrome = app.chrome;
    egui::Panel::top("toolbar")
        .exact_size(42.0)
        .frame(
            egui::Frame::NONE
                .fill(chrome.toolbar_bg)
                .inner_margin(egui::Margin::symmetric(10, 6)),
        )
        .show(ui, |ui| {
            if modal {
                ui.disable();
            }
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let sidebar_icon = if app.settings.appearance.show_sidebar {
                    "⏴"
                } else {
                    "☰"
                };
                if ui
                    .add(egui::Button::new(sidebar_icon).frame(false))
                    .on_hover_text("Toggle sidebar (Ctrl+B)")
                    .clicked()
                {
                    app.actions
                        .push(Action::TogglePanel(super::actions::Panel::Sidebar));
                }
                widgets::logo(ui, 22.0, &chrome);
                ui.label(RichText::new("NexTerm").strong().size(14.0));
                ui.add_space(10.0);
                ui.separator();

                for (p, label, tip) in [
                    (Protocol::Ssh, "+ SSH", "New SSH session (Ctrl+N)"),
                    (Protocol::Sftp, "+ SFTP", "New SFTP session"),
                    (Protocol::Ftp, "+ FTP", "New FTP / FTPS session"),
                ] {
                    if ui.button(label).on_hover_text(tip).clicked() {
                        app.actions.push(Action::NewSession {
                            protocol: p,
                            group: String::new(),
                        });
                    }
                }
                if ui
                    .button("▶ Local")
                    .on_hover_text("Open a local shell in a new tab")
                    .clicked()
                {
                    app.actions.push(Action::OpenLocalShell);
                }
                ui.separator();
                if ui
                    .button("🔍 Open")
                    .on_hover_text("Find and open a saved session (Ctrl+K)")
                    .clicked()
                {
                    app.actions.push(Action::FocusSearch);
                }
                if ui
                    .button("+ Tab")
                    .on_hover_text("New tab (Ctrl+Shift+T)")
                    .clicked()
                {
                    app.actions.push(Action::NewTab);
                }
                let split = app.workspace.split();
                ui.menu_button(
                    if split.is_some() {
                        "⊞ Split ⏺"
                    } else {
                        "⊞ Split"
                    },
                    |ui| {
                        if ui.button("Side by side").clicked() {
                            app.actions.push(Action::SetSplit(Some(SplitDir::Vertical)));
                            ui.close();
                        }
                        if ui.button("Stacked").clicked() {
                            app.actions
                                .push(Action::SetSplit(Some(SplitDir::Horizontal)));
                            ui.close();
                        }
                        if ui
                            .add_enabled(split.is_some(), egui::Button::new("Unsplit"))
                            .clicked()
                        {
                            app.actions.push(Action::SetSplit(None));
                            ui.close();
                        }
                    },
                );

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(egui::Button::new("⚙").frame(false))
                        .on_hover_text("Settings (Ctrl+,)")
                        .clicked()
                    {
                        app.actions.push(Action::OpenSettings);
                    }
                    if ui
                        .add(egui::Button::new("📊").frame(false))
                        .on_hover_text("Diagnostics")
                        .clicked()
                    {
                        app.actions.push(Action::ToggleDiagnostics);
                    }
                    theme_picker(ui, app);
                });
            });
        });
}

/// Theme combo box. Hovering an entry previews it live in the active tab.
fn theme_picker(ui: &mut egui::Ui, app: &mut NexTermApp) {
    let current = app.settings.terminal.default_theme.clone();
    let current_name = app.themes.get_or_default(&current).name.clone();
    egui::ComboBox::from_id_salt("toolbar_theme")
        .selected_text(format!("🎨 {current_name}"))
        .width(190.0)
        .height(460.0)
        .show_ui(ui, |ui| {
            ui.set_min_width(230.0);
            for t in app.themes.all() {
                let r = ui
                    .horizontal(|ui| {
                        widgets::theme_swatch(ui, t, egui::vec2(26.0, 16.0));
                        ui.selectable_label(t.id == current, t.name.as_str())
                    })
                    .inner;
                if r.hovered() {
                    app.view.hover_theme = Some(t.id.clone());
                }
                if r.clicked() {
                    app.actions.push(Action::SetGlobalTheme(t.id.clone()));
                }
            }
            ui.separator();
            if ui.button("Browse and customize themes…").clicked() {
                app.actions.push(Action::OpenThemes);
            }
        })
        .response
        .on_hover_text("Default terminal theme (hover an entry to preview)");
}
