//! Theme presets, JSON import/export and custom theme storage.

use rustermx::themes::manager::{parse_theme, ThemeManager, DEFAULT_THEME_ID};
use rustermx::themes::palette::{Rgb, TerminalTheme};
use std::collections::HashSet;

#[test]
fn at_least_25_unique_valid_builtins() {
    let (mgr, warnings) = ThemeManager::new(None);
    assert!(warnings.is_empty());
    let builtins = mgr.builtins();
    assert!(builtins.len() >= 25, "got {}", builtins.len());
    let ids: HashSet<_> = builtins.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids.len(), builtins.len(), "ids are unique");
    for t in builtins {
        t.validate().unwrap();
        assert_ne!(t.background, t.foreground, "{} is unreadable", t.name);
    }
    for required in [
        "dracula",
        "nord",
        "one-dark",
        "one-light",
        "monokai",
        "solarized-dark",
        "solarized-light",
        "gruvbox-dark",
        "gruvbox-light",
        "tokyo-night",
        "tokyo-night-storm",
        "catppuccin-mocha",
        "catppuccin-latte",
        "github-dark",
        "github-light",
        "everforest-dark",
        "everforest-light",
        "rose-pine",
        "kanagawa",
        "matrix",
        "cyberpunk",
        "iceberg",
        "molokai",
        "midnight-blue",
        "high-contrast",
    ] {
        assert!(mgr.get(required).is_some(), "missing preset {required}");
    }
    assert_eq!(mgr.get_or_default("does-not-exist").id, DEFAULT_THEME_ID);
}

#[test]
fn resolution_precedence() {
    let (mgr, _) = ThemeManager::new(None);
    assert_eq!(mgr.resolve("nord", None, None).id, "nord");
    assert_eq!(mgr.resolve("nord", Some("dracula"), None).id, "dracula");
    assert_eq!(
        mgr.resolve("nord", Some("dracula"), Some("matrix")).id,
        "matrix"
    );
    assert_eq!(
        mgr.resolve("nord", Some("gone"), None).id,
        "nord",
        "unknown overrides fall through"
    );
}

#[test]
fn json_round_trip_and_tolerant_import() {
    let (mgr, _) = ThemeManager::new(None);
    let t = mgr.get("dracula").unwrap();
    let json = serde_json::to_string(t).unwrap();
    let back: TerminalTheme = serde_json::from_str(&json).unwrap();
    assert_eq!(&back, t);

    // Alternative key names, short hex, no id, no optional colours.
    let mut ansi = String::new();
    for i in 0..16 {
        if i > 0 {
            ansi.push(',');
        }
        ansi.push_str("\"#123\"");
    }
    let text = format!(r##"{{"name":"Mine","bg":"#000","fg":"ffffff","palette":[{ansi}]}}"##);
    let t = parse_theme(&text).unwrap();
    assert_eq!(t.background, Rgb(0, 0, 0));
    assert_eq!(t.ansi[0], Rgb(0x11, 0x22, 0x33));
    assert_eq!(t.cursor_color(), t.foreground);

    assert!(
        parse_theme(r#"{"name":"x"}"#).is_err(),
        "palette is required"
    );
    assert!(parse_theme("not json").is_err());
}

#[test]
fn custom_themes_persist_and_cannot_shadow_builtins() {
    let dir = tempfile::tempdir().unwrap();
    let (mut mgr, _) = ThemeManager::new(Some(dir.path().to_path_buf()));
    let mut t = mgr.get("nord").unwrap().clone();
    t.name = "My Nord".into();
    t.background = Rgb(1, 2, 3);
    // Saving with a built-in id must not overwrite the built-in.
    let id = mgr.save_custom(t.clone()).unwrap();
    assert_ne!(id, "nord");
    assert!(id.starts_with("custom-"));
    assert_eq!(mgr.get("nord").unwrap().background, Rgb::from_hex(0x2e3440));

    // Reload from disk.
    let (mgr2, warnings) = ThemeManager::new(Some(dir.path().to_path_buf()));
    assert!(warnings.is_empty());
    assert_eq!(mgr2.get(&id).unwrap().background, Rgb(1, 2, 3));

    // Export, delete, import again.
    let file = dir.path().join("export.json");
    mgr.export_to(&id, &file).unwrap();
    mgr.delete_custom(&id).unwrap();
    assert!(mgr.get(&id).is_none());
    assert!(
        mgr.delete_custom("nord").is_err(),
        "built-ins cannot be deleted"
    );
    let imported = mgr.import_file(&file).unwrap();
    assert_eq!(mgr.get(&imported).unwrap().name, "My Nord");
    // Importing an identical theme again reuses it.
    assert_eq!(mgr.import_file(&file).unwrap(), imported);
}

#[test]
fn bad_theme_files_are_reported_not_fatal() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("broken.json"), "{").unwrap();
    let (mgr, warnings) = ThemeManager::new(Some(dir.path().to_path_buf()));
    assert_eq!(warnings.len(), 1);
    assert!(mgr.custom().is_empty());
}
