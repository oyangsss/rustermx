//! Colour primitives and the terminal theme model.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// An sRGB colour, serialized as `"#rrggbb"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub const BLACK: Rgb = Rgb(0, 0, 0);
    pub const WHITE: Rgb = Rgb(255, 255, 255);

    pub const fn from_hex(v: u32) -> Self {
        Rgb(
            ((v >> 16) & 0xff) as u8,
            ((v >> 8) & 0xff) as u8,
            (v & 0xff) as u8,
        )
    }

    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }

    /// Accepts `#rrggbb`, `rrggbb`, `#rgb` and `#rrggbbaa` (alpha ignored).
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim().trim_start_matches('#');
        if !s.is_ascii() {
            return None;
        }
        match s.len() {
            6 => u32::from_str_radix(s, 16).ok().map(Self::from_hex),
            8 => u32::from_str_radix(&s[..6], 16).ok().map(Self::from_hex),
            3 => {
                let v = u32::from_str_radix(s, 16).ok()?;
                let r = ((v >> 8) & 0xf) as u8;
                let g = ((v >> 4) & 0xf) as u8;
                let b = (v & 0xf) as u8;
                Some(Rgb(r * 17, g * 17, b * 17))
            }
            _ => None,
        }
    }

    pub fn to_array(self) -> [u8; 3] {
        [self.0, self.1, self.2]
    }

    pub fn from_array(a: [u8; 3]) -> Self {
        Rgb(a[0], a[1], a[2])
    }

    pub fn to_color32(self) -> eframe::egui::Color32 {
        eframe::egui::Color32::from_rgb(self.0, self.1, self.2)
    }

    /// Linear interpolation towards `other` (`t` = 0 → self, 1 → other).
    pub fn mix(self, other: Rgb, t: f32) -> Rgb {
        let t = t.clamp(0.0, 1.0);
        let f = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        Rgb(f(self.0, other.0), f(self.1, other.1), f(self.2, other.2))
    }

    /// Approximate perceived luminance in 0..=1.
    pub fn luminance(self) -> f32 {
        (0.2126 * self.0 as f32 + 0.7152 * self.1 as f32 + 0.0722 * self.2 as f32) / 255.0
    }
}

impl Serialize for Rgb {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for Rgb {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Rgb::parse(&s).ok_or_else(|| serde::de::Error::custom(format!("invalid colour '{s}'")))
    }
}

pub const ANSI_NAMES: [&str; 16] = [
    "Black",
    "Red",
    "Green",
    "Yellow",
    "Blue",
    "Magenta",
    "Cyan",
    "White",
    "Bright black",
    "Bright red",
    "Bright green",
    "Bright yellow",
    "Bright blue",
    "Bright magenta",
    "Bright cyan",
    "Bright white",
];

/// A terminal colour scheme. This is also the JSON import/export format;
/// a few common alternative key names are accepted on import.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TerminalTheme {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(alias = "bg")]
    pub background: Rgb,
    #[serde(alias = "fg")]
    pub foreground: Rgb,
    #[serde(default, alias = "cursor_color")]
    pub cursor: Option<Rgb>,
    #[serde(default)]
    pub cursor_text: Option<Rgb>,
    #[serde(default, alias = "selection", alias = "selection_bg")]
    pub selection_background: Option<Rgb>,
    #[serde(default, alias = "selection_fg")]
    pub selection_foreground: Option<Rgb>,
    /// The 16 ANSI colours: 0–7 normal, 8–15 bright.
    #[serde(alias = "palette", alias = "colors")]
    pub ansi: [Rgb; 16],
}

impl TerminalTheme {
    pub fn is_dark(&self) -> bool {
        self.background.luminance() < 0.5
    }

    pub fn cursor_color(&self) -> Rgb {
        self.cursor.unwrap_or(self.foreground)
    }

    pub fn cursor_text_color(&self) -> Rgb {
        self.cursor_text.unwrap_or(self.background)
    }

    pub fn selection_bg(&self) -> Rgb {
        self.selection_background
            .unwrap_or_else(|| self.background.mix(self.foreground, 0.25))
    }

    pub fn selection_fg(&self) -> Rgb {
        self.selection_foreground.unwrap_or(self.foreground)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("theme name is empty".into());
        }
        if self.name.len() > 80 {
            return Err("theme name is too long".into());
        }
        Ok(())
    }
}

/// Lower-case, dash-separated identifier derived from a name.
pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "theme".into()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_colours() {
        assert_eq!(Rgb::parse("#ff8000"), Some(Rgb(255, 128, 0)));
        assert_eq!(Rgb::parse("ff8000"), Some(Rgb(255, 128, 0)));
        assert_eq!(Rgb::parse("#f80"), Some(Rgb(255, 136, 0)));
        assert_eq!(Rgb::parse("#ff8000cc"), Some(Rgb(255, 128, 0)));
        assert_eq!(Rgb::parse("#zzzzzz"), None);
        assert_eq!(Rgb::parse("#ééé"), None);
        assert_eq!(Rgb(1, 2, 3).to_hex(), "#010203");
    }

    #[test]
    fn slugs() {
        assert_eq!(slugify("Tokyo Night Storm"), "tokyo-night-storm");
        assert_eq!(slugify("  ##  "), "theme");
        assert_eq!(slugify("Rosé Pine!"), "ros-pine");
    }
}
