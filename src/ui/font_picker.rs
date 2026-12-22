//! The terminal font list used by Settings › Terminal and the tab's ⋯ menu:
//! bundled fonts, each shown in its own face with a sample, then the
//! installed monospace fonts. Hovering an entry previews it in the open
//! terminals; a click picks it; Esc (closing the menu) keeps the old one.

use super::fonts::{self, BUILTIN, BUNDLED};
use super::tokens::{size, Tokens};
use eframe::egui::{self, Align2, FontFamily, FontId, Sense, Ui};

/// Shown under each bundled font, in that font.
pub const SAMPLE: &str = "0O 1lI {} => !=";

const ROW_W: f32 = size::PICKER_W;

/// The list; returns the settings value of a clicked font. While the pointer
/// is on an entry, its value is written to `hover`.
pub fn font_list(
    ui: &mut Ui,
    t: &Tokens,
    current: &str,
    hover: &mut Option<String>,
) -> Option<String> {
    let mut picked = None;
    egui::ScrollArea::vertical()
        .max_height(360.0)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            super::widgets::section_label(ui, "Bundled", t);
            for f in BUNDLED {
                let size = 14.0;
                let faces = fonts::terminal_faces(ui.ctx(), f.name, size);
                let r = row(
                    ui,
                    t,
                    f.name,
                    Some((&faces.regular, SAMPLE)),
                    current == f.name,
                );
                let r = r.on_hover_text(format!(
                    "Bundled · {}{}",
                    f.license,
                    if f.ligatures { " · ligatures" } else { "" }
                ));
                track(&r, f.name, hover, &mut picked);
            }
            let r = row(
                ui,
                t,
                BUILTIN,
                None,
                current == BUILTIN || current.is_empty(),
            );
            track(&r, BUILTIN, hover, &mut picked);

            ui.add_space(4.0);
            super::widgets::section_label(ui, "Installed", t);
            match fonts::system_fonts(ui.ctx()) {
                None => {
                    ui.label(
                        egui::RichText::new("Looking for installed fonts…").color(t.text_muted),
                    );
                }
                Some([]) => {
                    ui.label(
                        egui::RichText::new("No other monospace fonts are installed.")
                            .color(t.text_muted),
                    );
                }
                Some(list) => {
                    for f in list {
                        let r = row(ui, t, &f.name, None, current == f.name);
                        let tip = match &f.bold {
                            Some(b) => format!("{}\n{}", f.regular.display(), b.display()),
                            None => format!(
                                "{}\n(no bold face: bold text is drawn thicker)",
                                f.regular.display()
                            ),
                        };
                        let r = r.on_hover_text(tip);
                        track(&r, &f.name, hover, &mut picked);
                    }
                }
            }
            if std::path::Path::new(current).is_absolute() {
                ui.add_space(4.0);
                super::widgets::section_label(ui, "File", t);
                let label = fonts::font_label(current);
                row(ui, t, &label, None, true).on_hover_text(current);
            }
        });
    picked
}

fn track(r: &egui::Response, value: &str, hover: &mut Option<String>, picked: &mut Option<String>) {
    if r.gained_focus() {
        r.scroll_to_me(None);
    }
    if r.hovered() || (r.has_focus() && hover.is_none()) {
        *hover = Some(value.to_string());
    }
    if r.clicked() {
        *picked = Some(value.to_string());
    }
}

/// One entry: the name (in `face` when given) and a sample line under it.
fn row(
    ui: &mut Ui,
    t: &Tokens,
    name: &str,
    face: Option<(&FontId, &str)>,
    checked: bool,
) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(egui::vec2(ROW_W, size::PICKER_ROW), Sense::click());
    // The list opens on the font in use.
    if checked && super::motion::first_shown(ui, "font_list") {
        r.scroll_to_me(Some(egui::Align::Center));
    }
    if ui.is_rect_visible(rect) {
        super::motion::row_background(ui, rect, &r, t, false);
        let p = ui.painter();
        let x = rect.left() + 8.0;
        let name_font = match face {
            Some((font, _)) => FontId::new(13.0, font.family.clone()),
            None => FontId::new(13.0, FontFamily::Proportional),
        };
        p.text(
            egui::pos2(x, rect.center().y),
            Align2::LEFT_CENTER,
            name,
            name_font,
            t.text_primary,
        );
        if let Some((font, sample)) = face {
            p.text(
                egui::pos2(rect.right() - 30.0, rect.center().y),
                Align2::RIGHT_CENTER,
                sample,
                FontId::new(11.0, font.family.clone()),
                t.text_muted,
            );
        }
        if checked {
            let c = egui::Rect::from_center_size(
                egui::pos2(rect.right() - 14.0, rect.center().y),
                egui::vec2(14.0, 14.0),
            );
            super::icons::paint(p, c, super::icons::Icon::Check, t.accent);
        }
    }
    r
}
