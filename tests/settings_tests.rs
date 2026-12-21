//! Settings persistence and validation.

use nexterm::core::settings::{AppSettings, CursorStyle, UiMode};

#[test]
fn toml_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.toml");
    let mut s = AppSettings::defaults();
    s.terminal.font_size = 16.0;
    s.terminal.cursor_style = CursorStyle::Beam;
    s.appearance.mode = UiMode::MatchTerminal;
    s.general.default_download_dir = Some(dir.path().to_path_buf());
    s.save(&path).unwrap();
    let (loaded, warning) = AppSettings::load(&path);
    assert!(warning.is_none());
    assert_eq!(loaded, s);
}

#[test]
fn partial_file_uses_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.toml");
    std::fs::write(&path, "[terminal]\nfont_size = 20.0\n").unwrap();
    let (s, warning) = AppSettings::load(&path);
    assert!(warning.is_none());
    assert_eq!(s.terminal.font_size, 20.0);
    assert_eq!(s.ssh.default_port, 22);
    assert_eq!(s.terminal.default_theme, "nexterm-dark");
}

#[test]
fn out_of_range_values_are_clamped() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.toml");
    std::fs::write(
        &path,
        "[terminal]\nfont_size = 500.0\nscrollback_lines = 5\n[ssh]\ndefault_port = 0\nconnect_timeout_secs = 0\n[appearance]\nui_scale = 9.0\n",
    )
    .unwrap();
    let (s, _) = AppSettings::load(&path);
    assert_eq!(s.terminal.font_size, 40.0);
    assert_eq!(s.terminal.scrollback_lines, 100);
    assert_eq!(s.ssh.default_port, 22);
    assert_eq!(s.ssh.connect_timeout_secs, 1);
    assert_eq!(s.appearance.ui_scale, 2.0);
}

#[test]
fn invalid_file_resets_with_warning() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.toml");
    std::fs::write(&path, "this = = not toml").unwrap();
    let (s, warning) = AppSettings::load(&path);
    assert!(warning.is_some());
    assert_eq!(s, AppSettings::defaults());
    assert!(!path.exists(), "broken file moved aside");
}
