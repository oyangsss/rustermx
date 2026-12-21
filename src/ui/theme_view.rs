//! Theme gallery with live preview, typography controls and a custom
//! theme editor (create, edit, import, export, delete).

use super::actions::Action;
use super::terminal_preview::{self, PreviewOptions};
use super::widgets;
use crate::app::NexTermApp;
use crate::core::settings::{CursorStyle, MAX_FONT_SIZE, MIN_FONT_SIZE};
use crate::themes::palette::{Rgb, TerminalTheme, ANSI_NAMES};
use eframe::egui::{self, Align2, CornerRadius, FontId, RichText, Sense, Stroke, StrokeKind, Ui};

pub fn show(ui: &mut Ui, app: &mut NexTermApp) {
    let chrome = app.chrome;
    let global = app.settings.terminal.default_theme.clone();
    let selected_id = app
        .view
        .gallery_selected
        .clone()
        .filter(|id| app.themes.get(id).is_some())
        .unwrap_or_else(|| global.clone());

    // Keep the draft in sync with the selection (custom themes only).
    let is_builtin = app.themes.is_builtin(&selected_id);
    if is_builtin {
        app.view.theme_draft = None;
    } else if app.view.theme_draft.as_ref().map(|d| &d.id) != Some(&selected_id) {
        app.view.theme_draft = app.themes.get(&selected_id).cloned();
    }
    let shown: TerminalTheme = app
        .view
        .theme_draft
        .clone()
        .unwrap_or_else(|| app.themes.get_or_default(&selected_id).clone());

    egui::Panel::right("theme_detail")
        .resizable(true)
        .default_size(440.0)
        .size_range(360.0..=720.0)
        .frame(
            egui::Frame::NONE
                .fill(chrome.sidebar_bg)
                .inner_margin(egui::Margin::same(16)),
        )
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("theme_detail_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| detail(ui, app, &shown, is_builtin, &global));
        });

    egui::ScrollArea::vertical()
        .id_salt("theme_gallery")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(egui::Margin::same(20))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Terminal themes").size(20.0).strong());
                        ui.label(
                            RichText::new(format!("{} available", app.themes.len()))
                                .color(chrome.text_dim),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("📥 Import JSON…").clicked() {
                                app.actions.push(Action::ImportThemeFile);
                            }
                        });
                    });
                    ui.label(
                        RichText::new("Click to preview · double-click to make it the default")
                            .color(chrome.text_dim),
                    );
                    ui.add_space(12.0);
                    gallery_section(ui, app, "Built-in", true, &selected_id, &global);
                    ui.add_space(16.0);
                    gallery_section(ui, app, "Custom", false, &selected_id, &global);
                });
        });
}

fn gallery_section(
    ui: &mut Ui,
    app: &mut NexTermApp,
    title: &str,
    builtin: bool,
    selected: &str,
    global: &str,
) {
    let chrome = app.chrome;
    widgets::section_label(ui, title, &chrome);
    ui.add_space(6.0);
    let list: Vec<TerminalTheme> = if builtin {
        app.themes.builtins().to_vec()
    } else {
        app.themes.custom().to_vec()
    };
    if list.is_empty() {
        ui.label(
            RichText::new(
                "No custom themes yet. Select a theme and choose “Duplicate & customize”.",
            )
            .color(chrome.text_dim),
        );
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(12.0, 12.0);
        for t in &list {
            let resp = theme_card(ui, app, t, t.id == selected, t.id == global);
            if resp.clicked() {
                app.view.gallery_selected = Some(t.id.clone());
            }
            if resp.double_clicked() {
                app.actions.push(Action::SetGlobalTheme(t.id.clone()));
            }
        }
    });
}

fn theme_card(
    ui: &mut Ui,
    app: &NexTermApp,
    t: &TerminalTheme,
    selected: bool,
    is_default: bool,
) -> egui::Response {
    let chrome = app.chrome;
    let size = egui::vec2(172.0, 112.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let thumb = egui::Rect::from_min_size(rect.min, egui::vec2(size.x, 78.0));
        terminal_preview::thumbnail(ui, thumb, t);
        let p = ui.painter();
        let label_rect =
            egui::Rect::from_min_max(egui::pos2(rect.left(), thumb.bottom()), rect.max);
        p.rect_filled(
            label_rect,
            CornerRadius {
                nw: 0,
                ne: 0,
                sw: 8,
                se: 8,
            },
            chrome.card_bg,
        );
        p.text(
            egui::pos2(rect.left() + 10.0, label_rect.center().y),
            Align2::LEFT_CENTER,
            &t.name,
            FontId::proportional(12.5),
            chrome.text,
        );
        if is_default {
            p.text(
                egui::pos2(rect.right() - 10.0, label_rect.center().y),
                Align2::RIGHT_CENTER,
                "✔",
                FontId::proportional(12.0),
                chrome.success,
            );
        }
        let stroke = if selected {
            Stroke::new(2.0, chrome.accent)
        } else if resp.hovered() {
            Stroke::new(1.0, chrome.accent.gamma_multiply(0.6))
        } else {
            Stroke::new(1.0, chrome.border)
        };
        p.rect_stroke(rect, CornerRadius::same(8), stroke, StrokeKind::Inside);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn detail(
    ui: &mut Ui,
    app: &mut NexTermApp,
    shown: &TerminalTheme,
    is_builtin: bool,
    global: &str,
) {
    let chrome = app.chrome;
    ui.horizontal(|ui| {
        ui.label(RichText::new(&shown.name).size(18.0).strong());
        let tag = if is_builtin { "built-in" } else { "custom" };
        ui.label(RichText::new(tag).size(11.0).color(chrome.text_dim));
        if shown.id == global {
            ui.label(RichText::new("✔ default").size(11.0).color(chrome.success));
        }
    });
    ui.add_space(8.0);
    let opts = PreviewOptions {
        font_size: app.settings.terminal.font_size,
        line_height: app.settings.terminal.line_height,
        cursor_style: app.settings.terminal.cursor_style,
    };
    terminal_preview::show(ui, shown, &opts, 290.0);
    ui.add_space(10.0);

    ui.horizontal_wrapped(|ui| {
        if shown.id != global && widgets::primary_button(ui, &chrome, "Set as default").clicked() {
            app.actions.push(Action::SetGlobalTheme(shown.id.clone()));
        }
        if ui.button("Duplicate & customize").clicked() {
            let mut copy = shown.clone();
            copy.name = format!("{} (custom)", shown.name);
            copy.id = String::new();
            app.actions.push(Action::SaveCustomTheme(Box::new(copy)));
        }
        if ui.button("📤 Export JSON…").clicked() {
            app.actions.push(Action::ExportTheme(shown.id.clone()));
        }
    });

    ui.add_space(14.0);
    widgets::section_label(ui, "Typography & cursor", &chrome);
    ui.add_space(4.0);
    let t = &mut app.settings.terminal;
    let before = (t.font_size, t.line_height, t.cursor_style);
    egui::Grid::new("theme_typo")
        .num_columns(2)
        .spacing([12.0, 8.0])
        .show(ui, |ui| {
            ui.label("Font size");
            ui.add(egui::Slider::new(&mut t.font_size, MIN_FONT_SIZE..=MAX_FONT_SIZE).step_by(0.5));
            ui.end_row();
            ui.label("Line height");
            ui.add(egui::Slider::new(&mut t.line_height, 1.0..=2.0).step_by(0.05));
            ui.end_row();
            ui.label("Cursor");
            ui.horizontal(|ui| {
                for c in CursorStyle::ALL {
                    ui.radio_value(&mut t.cursor_style, *c, c.label());
                }
            });
            ui.end_row();
        });
    if (t.font_size, t.line_height, t.cursor_style) != before {
        app.mark_settings_dirty();
    }

    if is_builtin {
        ui.add_space(10.0);
        ui.label(
            RichText::new("Built-in themes are read-only. Duplicate one to edit its colours.")
                .size(12.0)
                .color(chrome.text_dim),
        );
        return;
    }
    let Some(draft) = app.view.theme_draft.as_mut() else {
        return;
    };
    ui.add_space(14.0);
    widgets::section_label(ui, "Edit colours", &chrome);
    ui.add_space(4.0);
    egui::Grid::new("theme_edit")
        .num_columns(2)
        .spacing([12.0, 8.0])
        .show(ui, |ui| {
            ui.label("Name");
            ui.add(egui::TextEdit::singleline(&mut draft.name).desired_width(220.0));
            ui.end_row();
            color_row(ui, "Background", &mut draft.background);
            color_row(ui, "Foreground", &mut draft.foreground);
            let mut cursor = draft.cursor_color();
            color_row(ui, "Cursor", &mut cursor);
            draft.cursor = Some(cursor);
            let mut sel = draft.selection_bg();
            color_row(ui, "Selection", &mut sel);
            draft.selection_background = Some(sel);
        });
    ui.add_space(6.0);
    ui.label("ANSI colours (normal / bright)");
    for row in 0..2 {
        ui.horizontal(|ui| {
            for i in 0..8 {
                let idx = row * 8 + i;
                let mut c = draft.ansi[idx].to_array();
                if egui::color_picker::color_edit_button_srgb(ui, &mut c)
                    .on_hover_text(ANSI_NAMES[idx])
                    .changed()
                {
                    draft.ansi[idx] = Rgb::from_array(c);
                }
            }
        });
    }
    let stored = app.themes.get(&draft.id).cloned();
    let changed = stored.as_ref() != Some(&*draft);
    let draft_copy = draft.clone();
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                changed,
                egui::Button::new(RichText::new("Save changes").strong()),
            )
            .clicked()
        {
            app.actions
                .push(Action::SaveCustomTheme(Box::new(draft_copy.clone())));
        }
        if ui
            .add_enabled(changed, egui::Button::new("Revert"))
            .clicked()
        {
            app.view.theme_draft = stored.clone();
        }
        if ui
            .button(RichText::new("🗑 Delete").color(chrome.danger))
            .clicked()
        {
            app.actions
                .push(Action::DeleteCustomTheme(draft_copy.id.clone()));
        }
    });
    if changed {
        ui.label(
            RichText::new("Unsaved changes — the preview shows them already.")
                .size(11.5)
                .color(chrome.warning),
        );
    }
}

fn color_row(ui: &mut Ui, label: &str, value: &mut Rgb) {
    ui.label(label);
    ui.horizontal(|ui| {
        let mut c = value.to_array();
        if egui::color_picker::color_edit_button_srgb(ui, &mut c).changed() {
            *value = Rgb::from_array(c);
        }
        let mut hex = value.to_hex();
        if ui
            .add(
                egui::TextEdit::singleline(&mut hex)
                    .desired_width(76.0)
                    .font(egui::TextStyle::Monospace),
            )
            .changed()
        {
            if let Some(v) = Rgb::parse(&hex) {
                *value = v;
            }
        }
    });
    ui.end_row();
}
