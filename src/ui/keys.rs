//! Shortcuts written as text ("Ctrl+Shift+C") for the settings file.

use eframe::egui::{Key, Modifiers};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Combo {
    pub mods: Modifiers,
    pub key: Key,
}

/// Fixed shortcuts of the application (Settings › Keyboard lists them).
pub const FIXED: &[(&str, &str)] = &[
    ("New tab", "Ctrl+Shift+T"),
    ("Close tab", "Ctrl+Shift+W"),
    ("Reopen closed tab", "Ctrl+Shift+R"),
    ("Duplicate tab", "Ctrl+Shift+D"),
    ("Hide tab", "Ctrl+Shift+H"),
    ("Search tabs", "Ctrl+Shift+P"),
    ("Next tab", "Ctrl+Tab"),
    ("Previous tab", "Ctrl+Shift+Tab"),
    ("Focus the other split pane", "Ctrl+Shift+O"),
    ("Find in terminal", "Ctrl+Shift+F"),
    ("Show or hide files", "Ctrl+Shift+E"),
    ("Lock now", "Ctrl+Shift+L"),
    ("Zoom in", "Ctrl+Equals"),
    ("Zoom out", "Ctrl+Minus"),
    ("Reset zoom", "Ctrl+0"),
    ("Full screen", "F11"),
];

impl Combo {
    pub fn new(key: Key, m: Modifiers) -> Self {
        Self {
            key,
            mods: Modifiers {
                alt: m.alt,
                ctrl: m.ctrl || m.command,
                shift: m.shift,
                ..Default::default()
            },
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        let mut m = Modifiers::NONE;
        let mut key = None;
        for part in text.split('+').map(str::trim) {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => m.ctrl = true,
                "shift" => m.shift = true,
                "alt" => m.alt = true,
                _ if key.is_none() => key = Some(Key::from_name(part)?),
                _ => return None,
            }
        }
        Some(Self { mods: m, key: key? })
    }

    pub fn label(self) -> String {
        let mut s = String::new();
        for (on, name) in [
            (self.mods.ctrl, "Ctrl+"),
            (self.mods.shift, "Shift+"),
            (self.mods.alt, "Alt+"),
        ] {
            if on {
                s.push_str(name);
            }
        }
        s + self.key.name()
    }

    /// Why this combination cannot be used for a terminal shortcut.
    pub fn problem(self) -> Option<String> {
        if let Some((what, _)) = FIXED.iter().find(|(_, k)| Self::parse(k) == Some(self)) {
            return Some(format!("{} is already used: {what}.", self.label()));
        }
        let m = self.mods;
        let function = matches!(self.key, Key::Insert) || self.key.name().starts_with('F');
        let function = function && self.key.name().len() > 1;
        if !m.ctrl && !m.alt && !(m.shift && function) {
            return Some("Use a combination with Ctrl or Alt (or Shift+Insert).".into());
        }
        if !m.shift && !function && m.ctrl != m.alt {
            return Some(format!(
                "{} belongs to the program in the terminal; add Shift.",
                self.label()
            ));
        }
        None
    }
}

/// A text with shortcuts as this system names them: on macOS they use Cmd,
/// except switching tabs (Cmd+Tab belongs to the system).
pub fn shown(text: &str) -> std::borrow::Cow<'_, str> {
    if !cfg!(target_os = "macos") || text.contains("Tab") {
        return text.into();
    }
    if text == "F11" {
        return "Ctrl+Cmd+F".into();
    }
    text.replace("Ctrl", "Cmd").into()
}

/// Is `key` with `m` one of the shortcuts in `list`?
pub fn matches(list: &[String], key: Key, m: Modifiers) -> bool {
    let c = Combo::new(key, m);
    list.iter().any(|s| Combo::parse(s) == Some(c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::settings::{DEFAULT_COPY_KEYS, DEFAULT_PASTE_KEYS};

    #[test]
    fn text_round_trips() {
        for s in DEFAULT_COPY_KEYS.iter().chain(&DEFAULT_PASTE_KEYS) {
            let c = Combo::parse(s).unwrap();
            assert_eq!(c.label(), *s);
            assert_eq!(c.problem(), None, "{s}");
        }
        for (_, s) in FIXED {
            assert!(Combo::parse(s).unwrap().problem().is_some(), "{s}");
        }
        assert_eq!(Combo::parse("Ctrl+"), None);
        assert_eq!(Combo::parse("Ctrl+Nope"), None);
    }

    #[test]
    fn shell_keys_are_refused() {
        for s in ["Ctrl+C", "Alt+B", "Insert", "Shift+A", "F"] {
            assert!(Combo::parse(s).unwrap().problem().is_some(), "{s}");
        }
        let list = vec!["Ctrl+Shift+C".to_string()];
        let cs = Modifiers::CTRL | Modifiers::SHIFT;
        assert!(matches(&list, Key::C, cs));
        assert!(!matches(&list, Key::C, Modifiers::CTRL));
    }
}
