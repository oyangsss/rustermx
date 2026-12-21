//! The terminal font list used by Settings › Terminal and the tab's ⋯ menu:
//! bundled fonts, each shown in its own face with a sample, then the
//! installed monospace fonts. Hovering an entry previews it in the open
//! terminals; a click picks it; Esc (closing the menu) keeps the old one.

use super::fonts::{self, BUILTIN, BUNDLED};
use super::tokens::{radius, Tokens};
use eframe::egui::{self, Align2, CornerRadius, FontFamily, FontId, Sense, Ui};

/// Shown under each bundled font, in that font.
pub const SAMPLE: &str = "0O 1lI {}[] => != ->";

const ROW_W: f32 = 300.0;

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
        .max_height(420.0)
        .show(ui, |ui| {
            super::widgets::section_label(ui, "Bundled", t);
            for f in BUNDLED {
                let size = 14.0;
                let faces = fonts::terminal_faces(ui.ctx(), f.name, size);
                let detail = if f.ligatures {
                    format!("{SAMPLE}   · ligatures")
                } else {
                    SAMPLE.to_string()
                };
                let r = row(
                    ui,
                    t,
                    f.name,
                    Some((&faces.regular, detail.as_str())),
                    current == f.name,
                );
                let r = r.on_hover_text(format!("Bundled · {}", f.license));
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
    if r.hovered() {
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
    let h = if face.is_some() { 42.0 } else { 26.0 };
    let (rect, r) = ui.allocate_exact_size(egui::vec2(ROW_W, h), Sense::click());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        if r.hovered() {
            p.rect_filled(rect, CornerRadius::same(radius::CONTROL), t.bg_hover);
        }
        let x = rect.left() + 8.0;
        let ui_font = FontId::new(13.0, FontFamily::Proportional);
        match face {
            Some((font, sample)) => {
                let name_font = FontId::new(14.0, font.family.clone());
                p.text(
                    egui::pos2(x, rect.top() + 4.0),
                    Align2::LEFT_TOP,
                    name,
                    name_font,
                    t.text_primary,
                );
                let sample_font = FontId::new(12.0, font.family.clone());
                p.text(
                    egui::pos2(x, rect.bottom() - 5.0),
                    Align2::LEFT_BOTTOM,
                    sample,
                    sample_font,
                    t.text_muted,
                );
            }
            None => {
                p.text(
                    egui::pos2(x, rect.center().y),
                    Align2::LEFT_CENTER,
                    name,
                    ui_font,
                    t.text_primary,
                );
            }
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
