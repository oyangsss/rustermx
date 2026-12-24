//! Design tokens: the single source of colour, size, radius and motion
//! values for the application chrome.
//!
//! Every view draws with these values. Hex colours appear in this file only
//! (terminal colour schemes live in `themes::presets`). The palette is
//! neutral; colour carries information (status, errors) and the accent marks
//! at most the active tab, the focus ring and one primary button per screen.
//!
//! The editor background and the accent follow the active terminal theme, so
//! switching a theme restyles the chrome on the next frame without a restart.

use crate::core::settings::{AppearanceSettings, UiMode};
use crate::themes::palette::{Rgb, TerminalTheme};
use eframe::egui::Color32;

/// The resolved colour tokens for one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tokens {
    pub dark: bool,
    /// Window, title, tab and status bars.
    pub bg_app: Color32,
    /// Sidebar and file panel.
    pub bg_panel: Color32,
    /// Behind the terminal and the active tab: the terminal theme background.
    pub bg_editor: Color32,
    /// The terminal theme foreground, for text drawn on `bg_editor`.
    pub editor_fg: Color32,
    /// Menus, dropdowns, tooltips and dialogs.
    pub bg_elevated: Color32,
    /// Text inputs.
    pub bg_input: Color32,
    /// Checkboxes, radio buttons and slider rails: they have no border, so
    /// the fill alone has to show where they are.
    pub bg_control: Color32,
    pub bg_hover: Color32,
    pub bg_selected: Color32,
    /// 1 px separators between panels.
    pub border_subtle: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    pub accent: Color32,
    /// Text on an accent fill.
    pub on_accent: Color32,
    pub ok: Color32,
    pub warn: Color32,
    pub err: Color32,
    /// Dims the window behind modal dialogs.
    pub scrim: Color32,
}

/// The fixed (theme-independent) part of a palette.
struct Base {
    bg_app: u32,
    bg_panel: u32,
    bg_elevated: u32,
    bg_input: u32,
    bg_hover: u32,
    bg_selected: u32,
    border_subtle: u32,
    text_primary: u32,
    text_secondary: u32,
    text_muted: u32,
    ok: u32,
    warn: u32,
    err: u32,
}

const DARK: Base = Base {
    bg_app: 0x17181b,
    bg_panel: 0x1c1d21,
    bg_elevated: 0x232428,
    bg_input: 0x141518,
    bg_hover: 0x26272c,
    bg_selected: 0x2d2e33,
    border_subtle: 0x26272b,
    text_primary: 0xd6d6d9,
    text_secondary: 0x9b9ba3,
    text_muted: 0x6c6c74,
    ok: 0x7fae7f,
    warn: 0xc9a45c,
    err: 0xc9776f,
};

const LIGHT: Base = Base {
    bg_app: 0xefeff1,
    bg_panel: 0xf6f6f7,
    bg_elevated: 0xffffff,
    bg_input: 0xffffff,
    bg_hover: 0xe6e6e9,
    bg_selected: 0xdddde1,
    border_subtle: 0xdedee2,
    text_primary: 0x1f1f23,
    text_secondary: 0x55555d,
    text_muted: 0x86868e,
    ok: 0x3f7f4a,
    warn: 0x8a6516,
    err: 0xa8463d,
};

/// Default custom accent, used when the accent is not taken from the theme.
pub const DEFAULT_ACCENT: Rgb = Rgb::from_hex(0xc8a96a);
/// Accent presets offered in Settings › Appearance: warm, muted hues that
/// stay calm next to the neutral chrome.
pub const ACCENT_PRESETS: [u32; 6] = [0xc8a96a, 0x8fb38a, 0x8aa8c8, 0xb592b8, 0xc98a74, 0xa3a3ab];
/// The close button's hover fill (the platform convention), with a white icon.
pub const CLOSE_HOVER: Color32 = Color32::from_rgb(0xc4, 0x2b, 0x1c);

/// Dark ink for text on light accents.
const INK: Rgb = Rgb::from_hex(0x17181b);

impl Tokens {
    /// Background of a control while it is held down.
    pub fn pressed(&self) -> Color32 {
        lerp_color(self.bg_selected, self.text_primary, 0.10)
    }

    /// Fill of a checkbox, radio button or slider handle under the pointer.
    pub fn control_hover(&self) -> Color32 {
        lerp_color(self.bg_control, self.text_primary, 0.12)
    }

    /// The tokens for chrome drawn on the terminal background (the session
    /// header, the active tab): text, hover and selection colours come from
    /// the terminal theme, so a light theme in a dark interface (or the other
    /// way round) stays readable.
    pub fn on_editor(&self) -> Tokens {
        let rgb = |c: Color32| Rgb(c.r(), c.g(), c.b());
        let bg = rgb(self.bg_editor);
        let mut fg = rgb(self.editor_fg);
        let dark = rel_luminance(bg) < rel_luminance(fg);
        let toward = if dark { Rgb::WHITE } else { Rgb::BLACK };
        for _ in 0..16 {
            if contrast(fg, bg) >= 4.6 {
                break;
            }
            fg = fg.mix(toward, 0.1);
        }
        let accent = readable_accent(rgb(self.accent), bg, dark);
        let c = Rgb::to_color32;
        Tokens {
            dark,
            bg_hover: c(bg.mix(fg, 0.07)),
            bg_selected: c(bg.mix(fg, 0.12)),
            bg_input: c(bg.mix(fg, 0.04)),
            bg_control: c(control(bg, fg)),
            border_subtle: c(bg.mix(fg, 0.1)),
            text_primary: c(fg),
            text_secondary: c(fg.mix(bg, 0.3)),
            text_muted: c(fg.mix(bg, 0.5)),
            accent: c(accent),
            on_accent: c(on(accent)),
            ..*self
        }
    }

    /// Dim tint of a file icon by extension: archives, code, images,
    /// documents, executables and keys each get a muted hue; everything else
    /// is plain text_muted.
    pub fn file_tint(&self, name: &str) -> Color32 {
        let ext = name
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_default();
        let hue: u32 = match ext.as_str() {
            "zip" | "gz" | "tgz" | "xz" | "bz2" | "zst" | "7z" | "rar" | "tar" | "deb" | "rpm" => {
                0xb08a5a
            }
            "rs" | "py" | "js" | "ts" | "go" | "c" | "h" | "cpp" | "java" | "rb" | "php" | "sh"
            | "ps1" => 0x7f9fb0,
            "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" | "ico" | "bmp" => 0xa07fa8,
            "md" | "txt" | "pdf" | "doc" | "docx" | "csv" | "log" => 0x8f9a86,
            "json" | "toml" | "yaml" | "yml" | "ini" | "conf" | "cfg" | "xml" | "env" => 0xa8a06a,
            "exe" | "msi" | "bin" | "appimage" | "so" | "dll" => 0xb07f74,
            "pem" | "key" | "pub" | "crt" | "ppk" => 0xb09a5a,
            _ => return self.text_muted,
        };
        let c = Color32::from_rgb((hue >> 16) as u8, (hue >> 8) as u8, hue as u8);
        // Toward the muted text colour so the list stays calm in both modes.
        lerp_color(self.text_muted, c, 0.65)
    }

    pub fn build(appearance: &AppearanceSettings, terminal: &TerminalTheme) -> Self {
        let accent = if appearance.accent_from_theme {
            theme_accent(terminal)
        } else {
            appearance.accent
        };
        match appearance.mode {
            UiMode::Dark => from_base(&DARK, true, terminal, accent),
            UiMode::Light => from_base(&LIGHT, false, terminal, accent),
            UiMode::MatchTerminal => derived(terminal, accent),
        }
    }
}

fn from_base(b: &Base, dark: bool, terminal: &TerminalTheme, accent: Rgb) -> Tokens {
    let editor = terminal.background;
    let c = |v: u32| Rgb::from_hex(v).to_color32();
    let bg = Rgb::from_hex(b.bg_app);
    let accent = readable_accent(accent, bg, dark);
    Tokens {
        dark,
        bg_app: c(b.bg_app),
        bg_panel: c(b.bg_panel),
        bg_editor: editor.to_color32(),
        editor_fg: terminal.foreground.to_color32(),
        bg_elevated: c(b.bg_elevated),
        bg_input: c(b.bg_input),
        bg_control: control(
            Rgb::from_hex(if dark { b.bg_elevated } else { b.bg_app }),
            Rgb::from_hex(b.text_primary),
        )
        .to_color32(),
        bg_hover: c(b.bg_hover),
        bg_selected: c(b.bg_selected),
        border_subtle: c(b.border_subtle),
        text_primary: c(b.text_primary),
        text_secondary: c(b.text_secondary),
        text_muted: c(b.text_muted),
        accent: accent.to_color32(),
        on_accent: on(accent).to_color32(),
        ok: c(b.ok),
        warn: c(b.warn),
        err: c(b.err),
        scrim: scrim(dark),
    }
}

/// Every chrome colour derived from the terminal theme ("Match terminal").
fn derived(t: &TerminalTheme, accent: Rgb) -> Tokens {
    let (bg, fg) = (t.background, t.foreground);
    let dark = t.is_dark();
    let (toward, base) = if dark {
        (Rgb::WHITE, &DARK)
    } else {
        (Rgb::BLACK, &LIGHT)
    };
    let away = if dark { Rgb::BLACK } else { Rgb::WHITE };
    let app = bg.mix(away, 0.18);
    let accent = readable_accent(accent, app, dark);
    // Some themes (Solarized) sit below AA for body text; lift the chrome's.
    let mut fg = fg;
    for _ in 0..16 {
        let worst = [app, bg.mix(toward, 0.06), bg.mix(away, 0.08)]
            .into_iter()
            .map(|b| contrast(fg, b))
            .fold(f32::MAX, f32::min);
        if worst >= 4.6 {
            break;
        }
        fg = fg.mix(toward, 0.1);
    }
    let c = Rgb::to_color32;
    Tokens {
        dark,
        bg_app: c(app),
        bg_panel: c(bg.mix(away, 0.08)),
        bg_editor: c(bg),
        editor_fg: c(t.foreground),
        bg_elevated: c(bg.mix(toward, 0.06)),
        bg_input: c(bg.mix(away, 0.3)),
        bg_control: c(control(bg.mix(toward, 0.06), fg)),
        bg_hover: c(bg.mix(toward, 0.06)),
        bg_selected: c(bg.mix(toward, 0.11)),
        border_subtle: c(bg.mix(toward, 0.07)),
        text_primary: c(fg),
        text_secondary: c(fg.mix(bg, 0.3)),
        text_muted: c(fg.mix(bg, 0.5)),
        accent: c(accent),
        on_accent: c(on(accent)),
        ok: c(Rgb::from_hex(base.ok)),
        warn: c(Rgb::from_hex(base.warn)),
        err: c(Rgb::from_hex(base.err)),
        scrim: scrim(dark),
    }
}

/// Fill of a borderless control. `bg` is the background nearest to the text
/// colour, so that it stands out on the others too: clearly off it, yet far
/// enough from the text colour that a check mark on it stays readable.
fn control(bg: Rgb, fg: Rgb) -> Rgb {
    bg.mix(fg, 0.24)
}

fn scrim(dark: bool) -> Color32 {
    if dark {
        Color32::from_black_alpha(110)
    } else {
        Color32::from_black_alpha(60)
    }
}

fn on(accent: Rgb) -> Rgb {
    if accent.luminance() > 0.5 {
        INK
    } else {
        Rgb::WHITE
    }
}

/// The accent a terminal theme implies: its yellow, softened toward the
/// foreground (Kanagawa's `#c0a36e` becomes a dim carp yellow).
pub fn theme_accent(t: &TerminalTheme) -> Rgb {
    t.ansi[3].mix(t.foreground, 0.12)
}

/// Keeps the accent visible against `bg` (at least 3:1, the WCAG figure for
/// non-text indicators).
fn readable_accent(mut accent: Rgb, bg: Rgb, dark: bool) -> Rgb {
    let target = if dark { Rgb::WHITE } else { Rgb::BLACK };
    for _ in 0..12 {
        if contrast(accent, bg) >= 3.0 {
            break;
        }
        accent = accent.mix(target, 0.12);
    }
    accent
}

/// WCAG relative luminance.
fn rel_luminance(c: Rgb) -> f32 {
    let ch = |v: u8| {
        let s = v as f32 / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * ch(c.0) + 0.7152 * ch(c.1) + 0.0722 * ch(c.2)
}

/// WCAG contrast ratio between two colours (1.0 – 21.0).
pub fn contrast(a: Rgb, b: Rgb) -> f32 {
    let (la, lb) = (rel_luminance(a), rel_luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Colour of an OS mark in the session list: the only colour source there.
/// `None` for unknown systems, which get no mark.
pub fn os_color(os: crate::core::session::OsKind) -> Option<Color32> {
    use crate::core::session::OsKind::*;
    let hex = match os {
        Auto => return None,
        Ubuntu => 0xd9653b,
        Debian => 0xc0426a,
        CentOs => 0x9a5a96,
        RedHat => 0xc8483e,
        Fedora => 0x4f86b8,
        Alpine => 0x3f78a0,
        Arch => 0x3d8fc0,
        FreeBsd => 0xb24a44,
        Windows => 0x3c88c8,
        MacOs => 0x9aa0a6,
        Linux => 0xb7a46a,
    };
    Some(Rgb::from_hex(hex).to_color32())
}

/// Status colours: connected, connecting, error.
pub fn status_color(t: &Tokens, status: Status) -> Option<Color32> {
    match status {
        Status::Idle => None,
        Status::Connected => Some(t.ok),
        Status::Connecting => Some(t.warn),
        Status::Error => Some(t.err),
    }
}

/// Connection state as the chrome shows it. Idle sessions get no dot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Idle,
    Connecting,
    Connected,
    Error,
}

/// Pixel sizes on the 4 px grid.
pub mod size {
    pub const ROW: f32 = 26.0;
    /// Rows of the theme and font lists.
    pub const PICKER_ROW: f32 = 28.0;
    /// Width of the theme and font popovers.
    pub const PICKER_W: f32 = 320.0;
    pub const TAB: f32 = 32.0;
    pub const TOOLBAR: f32 = 36.0;
    /// The custom title bar (menus and window buttons).
    pub const TITLEBAR: f32 = 36.0;
    /// Hit area of a window button (minimise, maximise, close).
    pub const WINDOW_BUTTON_W: f32 = 46.0;
    /// Width of the window edges that resize an undecorated window.
    pub const RESIZE_EDGE: f32 = 4.0;
    pub const STATUS: f32 = 24.0;
    pub const ICON: f32 = 16.0;
    pub const ICON_STROKE: f32 = 1.5;
    /// Hit area of an icon-only button.
    pub const ICON_BUTTON: f32 = 26.0;
    /// Width of the active-tab and selected-row indicator bars.
    pub const INDICATOR: f32 = 2.0;
    pub const TERMINAL_PADDING: f32 = 10.0;
    /// Overlay scrollbar width.
    pub const SCROLLBAR: f32 = 6.0;
    pub const STATUS_DOT: f32 = 6.0;
    pub const OS_ICON: f32 = 14.0;
}

/// Corner radii.
pub mod radius {
    /// Inputs, buttons, rows.
    pub const CONTROL: u8 = 4;
    /// Menus, dialogs, toasts; the maximum anywhere.
    pub const MENU: u8 = 6;
}

/// The three UI text sizes, relative to the configured base size (12.5).
pub mod text {
    pub const META_DELTA: f32 = -1.5;
    pub const TITLE_DELTA: f32 = 1.5;
    /// Technical data (hosts, paths, sizes) in the mono face.
    pub const DATA_DELTA: f32 = -0.5;
}

/// Durations in seconds; all 0 when reduced motion is requested. The curves
/// are `ease_out` and `ease_in` in [`super::motion`].
pub mod motion {
    /// Hover, pressed, closing.
    pub const FAST: f32 = 0.09;
    /// Menus, popovers and dialogs opening.
    pub const BASE: f32 = 0.14;
    /// Panels, toasts.
    pub const SLOW: f32 = 0.20;
    pub const HOVER: f32 = FAST;
}

/// Linear blend of two colours (`t` = 0 gives `a`).
fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::themes::presets::builtin_themes;

    fn rgb(c: Color32) -> Rgb {
        Rgb(c.r(), c.g(), c.b())
    }

    #[test]
    fn primary_text_meets_wcag_aa_in_both_modes() {
        let themes = builtin_themes();
        for mode in [UiMode::Dark, UiMode::Light, UiMode::MatchTerminal] {
            for t in &themes {
                let a = AppearanceSettings {
                    mode,
                    ..Default::default()
                };
                let k = Tokens::build(&a, t);
                for bg in [k.bg_app, k.bg_panel, k.bg_elevated] {
                    let ratio = contrast(rgb(k.text_primary), rgb(bg));
                    assert!(ratio >= 4.5, "{mode:?}/{}: {ratio:.2}", t.id);
                }
            }
        }
    }

    #[test]
    fn editor_and_accent_follow_the_terminal_theme() {
        let themes = builtin_themes();
        let kanagawa = themes.iter().find(|t| t.id == "kanagawa").unwrap();
        let other = themes.iter().find(|t| t.id != "kanagawa").unwrap();
        let a = AppearanceSettings {
            mode: UiMode::Dark,
            ..Default::default()
        };
        let k1 = Tokens::build(&a, kanagawa);
        let k2 = Tokens::build(&a, other);
        assert_eq!(k1.bg_editor, kanagawa.background.to_color32());
        assert_ne!(k1.bg_editor, k2.bg_editor);
        assert_ne!(k1.accent, k2.accent);
        // A dim carp yellow, close to #c8a96a.
        let acc = rgb(k1.accent);
        assert!(acc.0 > acc.2 + 50 && acc.1 > acc.2 + 30, "{acc:?}");
        // The neutral chrome itself does not change.
        assert_eq!(k1.bg_app, k2.bg_app);
    }

    #[test]
    fn chrome_on_the_terminal_background_stays_readable() {
        // Every theme under a dark and a light interface: header text on the
        // terminal background meets AA.
        for mode in [UiMode::Dark, UiMode::Light] {
            let a = AppearanceSettings {
                mode,
                ..Default::default()
            };
            for t in builtin_themes() {
                let e = Tokens::build(&a, &t).on_editor();
                let ratio = contrast(rgb(e.text_primary), rgb(e.bg_editor));
                assert!(ratio >= 4.5, "{} in {mode:?}: {ratio:.2}", t.id);
            }
        }
    }

    #[test]
    fn the_whole_interface_follows_the_theme_by_default() {
        let a = AppearanceSettings::default();
        let mut seen = std::collections::HashSet::new();
        let themes = builtin_themes();
        for t in &themes {
            let k = Tokens::build(&a, t);
            assert_eq!(k.dark, t.is_dark(), "{}", t.id);
            seen.insert((k.bg_app, k.bg_panel, k.text_primary));
        }
        assert!(seen.len() > themes.len() / 2, "the chrome must change");
    }

    #[test]
    fn unchecked_controls_are_visible_and_their_marks_readable() {
        for mode in [UiMode::Dark, UiMode::Light, UiMode::MatchTerminal] {
            let a = AppearanceSettings {
                mode,
                ..Default::default()
            };
            for t in builtin_themes() {
                let k = Tokens::build(&a, &t);
                let fill = rgb(k.bg_control);
                for bg in [k.bg_app, k.bg_panel, k.bg_elevated] {
                    let r = contrast(fill, rgb(bg));
                    assert!(r >= 1.3, "{} in {mode:?}: box {r:.2}", t.id);
                }
                let mark = contrast(rgb(k.text_primary), fill);
                assert!(mark >= 3.0, "{} in {mode:?}: mark {mark:.2}", t.id);
            }
        }
    }

    #[test]
    fn accent_is_not_blue() {
        for t in builtin_themes() {
            let k = Tokens::build(&AppearanceSettings::default(), &t);
            let c = rgb(k.accent);
            assert!(
                !(c.2 as i32 > c.0 as i32 + 40 && c.2 > c.1),
                "{}: accent {c:?} is blue",
                t.id
            );
        }
    }
}
