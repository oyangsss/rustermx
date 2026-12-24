//! Settings persistence and validation.

use rustermx::core::settings::{AppSettings, CursorStyle, UiMode};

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
    assert_eq!(s.terminal.default_theme, "rustermx-dark");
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

#[test]
fn zoom_defaults_and_stepping() {
    let z = AppSettings::defaults().terminal.zoom;
    assert_eq!((z.min, z.max, z.step), (8.0, 32.0, 1.0));
    assert!(z.mouse_wheel && z.keyboard);
    assert_eq!(z.zoomed(14.0, 1.0), 15.0);
    assert_eq!(z.zoomed(14.0, -3.0), 11.0);
    assert_eq!(z.zoomed(9.0, -5.0), 8.0, "clamped to the minimum");
    assert_eq!(z.zoomed(31.0, 5.0), 32.0, "clamped to the maximum");
    assert_eq!(
        z.clamp(f32::NAN),
        rustermx::core::settings::DEFAULT_FONT_SIZE
    );
    assert_eq!(z.zoomed(13.5, 1.0), 14.0, "off-grid sizes step to the grid");
    assert_eq!(z.zoomed(13.5, -1.0), 13.0);
}

#[test]
fn settings_without_new_fields_still_load() {
    // A settings file from before tab management / zoom existed.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.toml");
    std::fs::write(
        &path,
        "[terminal]\nfont_size = 20.0\n\n[appearance]\nshow_sidebar = false\n",
    )
    .unwrap();
    let (s, warning) = AppSettings::load(&path);
    assert!(warning.is_none(), "{warning:?}");
    assert_eq!(s.terminal.font_size, 20.0);
    assert!(!s.appearance.show_sidebar);
    assert!(s.appearance.show_tab_bar && s.appearance.split_terminals);
    assert_eq!(s.terminal.zoom.max, 32.0);
}

#[test]
fn zoom_range_is_repaired() {
    let mut s = AppSettings::defaults();
    s.terminal.zoom.min = 40.0;
    s.terminal.zoom.max = 10.0;
    s.terminal.zoom.step = 0.0;
    s.terminal.font_size = 50.0;
    s.sanitize();
    let z = &s.terminal.zoom;
    assert!(z.min <= z.max && z.step > 0.0);
    assert!(z.min <= s.terminal.font_size && s.terminal.font_size <= z.max);
}

#[test]
fn default_theme_survives_a_restart_in_each_interface_mode() {
    use rustermx::core::settings::FOLLOW_INTERFACE_THEME;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.toml");
    let mut s = AppSettings::defaults();
    *s.terminal.global_theme_mut(UiMode::Dark) = "dracula".into();
    *s.terminal.global_theme_mut(UiMode::Light) = FOLLOW_INTERFACE_THEME.into();
    s.save(&path).unwrap();
    let (loaded, _) = AppSettings::load(&path);
    assert_eq!(loaded.terminal.global_theme(UiMode::Dark), "dracula");
    assert_eq!(
        loaded.terminal.global_theme(UiMode::MatchTerminal),
        "dracula"
    );
    // "Follow interface" is stored as such and shown as RustermX's own theme.
    assert_eq!(
        loaded.terminal.global_theme_setting(UiMode::Light),
        FOLLOW_INTERFACE_THEME
    );
    assert_eq!(
        loaded.terminal.global_theme(UiMode::Light),
        "rustermx-light"
    );
}

#[test]
fn config_from_before_the_appearance_settings_opens_with_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.toml");
    // Only fields of the first public preview.
    std::fs::write(
        &path,
        "version = 1\n[terminal]\nfont_family = \"Built-in monospace\"\nfont_size = 14.0\ndefault_theme = \"nord\"\n[appearance]\nmode = \"light\"\n",
    )
    .unwrap();
    let (s, warning) = AppSettings::load(&path);
    assert!(warning.is_none(), "{warning:?}");
    assert_eq!(s.terminal.default_theme, "nord");
    assert_eq!(s.terminal.global_theme(UiMode::Light), "rustermx-light");
    assert_eq!(s.terminal.font_family, "JetBrains Mono");
}

#[test]
fn themes_chosen_in_nexterm_are_kept() {
    let mut s: AppSettings = toml::from_str(
        "[terminal]\ndefault_theme = \"nexterm-light\"\ndefault_light_theme = \"nexterm-dark\"\n",
    )
    .unwrap();
    s.sanitize();
    assert_eq!(s.terminal.default_theme, "rustermx-light");
    assert_eq!(s.terminal.default_light_theme, "rustermx-dark");
}

#[test]
fn a_new_install_matches_the_terminal_theme_and_a_chosen_mode_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.toml");
    let (mut s, _) = AppSettings::load(&path);
    assert_eq!(s.appearance.mode, UiMode::MatchTerminal);
    // Settings written before this became the default name their mode.
    for mode in [UiMode::Dark, UiMode::Light] {
        s.appearance.mode = mode;
        s.save(&path).unwrap();
        assert_eq!(AppSettings::load(&path).0.appearance.mode, mode);
    }
}
