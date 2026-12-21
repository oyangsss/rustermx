//! Every non-ASCII symbol used in UI source must be covered by the bundled
//! fonts, otherwise it renders as a "tofu" box.

use egui::epaint::text::{FontDefinitions, Fonts, TextOptions};
use egui::{FontFamily, FontId};

fn ui_symbols() -> Vec<(String, char)> {
    let mut out = Vec::new();
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui");
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "rs") {
            let text = std::fs::read_to_string(&path).unwrap();
            for line in text.lines() {
                let code = line.split("//").next().unwrap_or("");
                for c in code.chars() {
                    // Typographic punctuation (— “ ” …) lives in the base fonts;
                    // we only police symbol-like code points.
                    if (c as u32) >= 0x2190 && !c.is_whitespace() {
                        out.push((path.file_name().unwrap().to_string_lossy().into(), c));
                    }
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

#[test]
fn all_ui_symbols_have_glyphs() {
    // The UI face is the bundled Inter, ahead of egui's default fonts.
    let mut defs = FontDefinitions::default();
    defs.font_data.insert(
        "inter".into(),
        std::sync::Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/fonts/Inter-Regular.ttf"
        ))),
    );
    defs.families
        .get_mut(&FontFamily::Proportional)
        .unwrap()
        .insert(0, "inter".into());
    let mut fonts = Fonts::new(TextOptions::default(), defs);
    let font = FontId::new(13.0, FontFamily::Proportional);
    let missing: Vec<_> = ui_symbols()
        .into_iter()
        .filter(|(_, c)| *c != '\u{fe0f}' && !fonts.has_glyph(&font, *c))
        .map(|(f, c)| format!("{f}: {c} (U+{:04X})", c as u32))
        .collect();
    assert!(
        missing.is_empty(),
        "symbols without glyphs:\n{}",
        missing.join("\n")
    );
}
