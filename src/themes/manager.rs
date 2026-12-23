//! Owns built-in and custom themes. Custom themes are stored one per file
//! in `<config>/themes/<id>.json` using the [`TerminalTheme`] JSON format.

use super::palette::{slugify, TerminalTheme};
use super::presets::builtin_themes;
use crate::utils::fs::write_atomic;
use std::path::{Path, PathBuf};

pub const DEFAULT_THEME_ID: &str = "rustermx-dark";
/// Inherited theme in a light interface.
pub const DEFAULT_LIGHT_THEME_ID: &str = "rustermx-light";
/// The id of a theme under the application's old name, as it is now.
pub fn current_id(id: &str) -> &str {
    match id {
        "nexterm-dark" => DEFAULT_THEME_ID,
        "nexterm-light" => DEFAULT_LIGHT_THEME_ID,
        id => id,
    }
}

const CUSTOM_PREFIX: &str = "custom-";

#[derive(Debug, thiserror::Error)]
pub enum ThemeError {
    #[error("theme '{0}' was not found")]
    NotFound(String),
    #[error("built-in theme '{0}' cannot be changed or deleted")]
    BuiltIn(String),
    #[error("invalid theme: {0}")]
    Invalid(String),
    #[error("could not read the theme file: {0}")]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

pub struct ThemeManager {
    builtins: Vec<TerminalTheme>,
    custom: Vec<TerminalTheme>,
    dir: Option<PathBuf>,
}

impl ThemeManager {
    /// Loads custom themes from `dir` (if any). Returns load warnings.
    pub fn new(dir: Option<PathBuf>) -> (Self, Vec<String>) {
        let mut mgr = Self {
            builtins: builtin_themes(),
            custom: Vec::new(),
            dir,
        };
        let mut warnings = Vec::new();
        if let Some(dir) = mgr.dir.clone() {
            if let Ok(entries) = std::fs::read_dir(&dir) {
                let mut files: Vec<PathBuf> = entries
                    .filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| p.extension().is_some_and(|x| x == "json"))
                    .collect();
                files.sort();
                for path in files {
                    match load_file(&path) {
                        Ok(mut theme) => {
                            let stem = path
                                .file_stem()
                                .map(|s| s.to_string_lossy().to_string())
                                .unwrap_or_default();
                            theme.id = stem;
                            if mgr.get(&theme.id).is_none() {
                                mgr.custom.push(theme);
                            }
                        }
                        Err(e) => {
                            warnings.push(format!("Theme file {} was skipped: {e}", path.display()))
                        }
                    }
                }
            }
        }
        (mgr, warnings)
    }

    pub fn builtins(&self) -> &[TerminalTheme] {
        &self.builtins
    }

    pub fn custom(&self) -> &[TerminalTheme] {
        &self.custom
    }

    pub fn all(&self) -> impl Iterator<Item = &TerminalTheme> {
        self.builtins.iter().chain(self.custom.iter())
    }

    pub fn len(&self) -> usize {
        self.builtins.len() + self.custom.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, id: &str) -> Option<&TerminalTheme> {
        let id = current_id(id);
        self.all().find(|t| t.id == id)
    }

    pub fn get_or_default(&self, id: &str) -> &TerminalTheme {
        self.get(id)
            .or_else(|| self.get(DEFAULT_THEME_ID))
            .unwrap_or(&self.builtins[0])
    }

    pub fn is_builtin(&self, id: &str) -> bool {
        self.builtins.iter().any(|t| t.id == id)
    }

    /// Tab override → session override → global default.
    pub fn resolve(
        &self,
        global: &str,
        session: Option<&str>,
        tab: Option<&str>,
    ) -> &TerminalTheme {
        tab.and_then(|id| self.get(id))
            .or_else(|| session.and_then(|id| self.get(id)))
            .unwrap_or_else(|| self.get_or_default(global))
    }

    /// A free id for a custom theme called `name`.
    pub fn unique_id(&self, name: &str) -> String {
        let base = format!("{CUSTOM_PREFIX}{}", slugify(name));
        let mut id = base.clone();
        let mut n = 2;
        while self.get(&id).is_some() {
            id = format!("{base}-{n}");
            n += 1;
        }
        id
    }

    /// Creates or updates a custom theme and writes it to disk.
    /// An empty id or an id that belongs to a built-in gets a fresh id.
    pub fn save_custom(&mut self, mut theme: TerminalTheme) -> Result<String, ThemeError> {
        theme.validate().map_err(ThemeError::Invalid)?;
        theme.name = theme.name.trim().to_string();
        if theme.id.is_empty() || self.is_builtin(&theme.id) || !is_safe_id(&theme.id) {
            theme.id = self.unique_id(&theme.name);
        }
        if let Some(dir) = &self.dir {
            let json = serde_json::to_string_pretty(&theme)?;
            write_atomic(&dir.join(format!("{}.json", theme.id)), json.as_bytes())?;
        }
        let id = theme.id.clone();
        match self.custom.iter_mut().find(|t| t.id == id) {
            Some(slot) => *slot = theme,
            None => self.custom.push(theme),
        }
        Ok(id)
    }

    pub fn delete_custom(&mut self, id: &str) -> Result<(), ThemeError> {
        if self.is_builtin(id) {
            return Err(ThemeError::BuiltIn(id.into()));
        }
        let idx = self
            .custom
            .iter()
            .position(|t| t.id == id)
            .ok_or_else(|| ThemeError::NotFound(id.into()))?;
        if let Some(dir) = &self.dir {
            let path = dir.join(format!("{id}.json"));
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        self.custom.remove(idx);
        Ok(())
    }

    /// Adds a theme coming from a file or backup. Identical existing themes
    /// are reused; otherwise the theme is stored as a new custom theme.
    pub fn import_theme(&mut self, mut theme: TerminalTheme) -> Result<String, ThemeError> {
        theme.validate().map_err(ThemeError::Invalid)?;
        if let Some(existing) = self.all().find(|t| same_colors(t, &theme)) {
            return Ok(existing.id.clone());
        }
        if theme.id.is_empty() || self.get(&theme.id).is_some() || !is_safe_id(&theme.id) {
            theme.id = self.unique_id(&theme.name);
        }
        self.save_custom(theme)
    }

    pub fn import_file(&mut self, path: &Path) -> Result<String, ThemeError> {
        let theme = load_file(path)?;
        self.import_theme(theme)
    }

    pub fn export_to(&self, id: &str, path: &Path) -> Result<(), ThemeError> {
        let theme = self
            .get(id)
            .ok_or_else(|| ThemeError::NotFound(id.into()))?;
        let json = serde_json::to_string_pretty(theme)?;
        write_atomic(path, json.as_bytes())?;
        Ok(())
    }
}

/// Parses a theme JSON document.
pub fn parse_theme(text: &str) -> Result<TerminalTheme, ThemeError> {
    let theme: TerminalTheme = serde_json::from_str(text)?;
    theme.validate().map_err(ThemeError::Invalid)?;
    Ok(theme)
}

fn load_file(path: &Path) -> Result<TerminalTheme, ThemeError> {
    let text = std::fs::read_to_string(path)?;
    parse_theme(&text)
}

/// Ids become file names, so only allow a conservative character set.
fn is_safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

fn same_colors(a: &TerminalTheme, b: &TerminalTheme) -> bool {
    a.name == b.name
        && a.background == b.background
        && a.foreground == b.foreground
        && a.ansi == b.ansi
        && a.cursor == b.cursor
        && a.selection_background == b.selection_background
}
