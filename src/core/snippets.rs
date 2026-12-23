//! Saved commands ("snippets"), kept in `snippets.json`.
//!
//! A command may contain placeholders: `{{service}}` or, with a suggestion,
//! `{{service=nginx}}`. They are asked for before the text is sent. Other
//! uses of double braces (`{{.Names}}` in a docker format) are left alone.

use crate::utils::fs::{quarantine, read_optional};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use uuid::Uuid;

const FORMAT: &str = "rustermx.snippets";
const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Snippet {
    pub id: Uuid,
    pub name: String,
    pub command: String,
    /// Press Enter after the text.
    pub run: bool,
}

impl Default for Snippet {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            name: String::new(),
            command: String::new(),
            run: false,
        }
    }
}

/// A placeholder of a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variable {
    pub name: String,
    pub value: String,
}

/// The next placeholder at or after `from`: its range, name and suggestion.
fn next_placeholder(text: &str, from: usize) -> Option<(std::ops::Range<usize>, &str, &str)> {
    let mut at = from;
    while let Some(i) = text[at..].find("{{") {
        let start = at + i;
        let inner = start + 2;
        let len = text[inner..].find("}}")?;
        let body = &text[inner..inner + len];
        let (name, value) = body.split_once('=').unwrap_or((body, ""));
        let name = name.trim();
        let valid = name.starts_with(|c: char| c.is_alphabetic())
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | ' '));
        if valid {
            return Some((start..inner + len + 2, name, value));
        }
        at = start + 1;
        while !text.is_char_boundary(at) {
            at += 1;
        }
    }
    None
}

impl Snippet {
    /// The placeholders, each name once.
    pub fn variables(&self) -> Vec<Variable> {
        let mut out: Vec<Variable> = Vec::new();
        let mut at = 0;
        while let Some((range, name, value)) = next_placeholder(&self.command, at) {
            if !out.iter().any(|v| v.name == name) {
                out.push(Variable {
                    name: name.into(),
                    value: value.into(),
                });
            }
            at = range.end;
        }
        out
    }

    /// The command with its placeholders replaced.
    pub fn fill(&self, values: &[Variable]) -> String {
        let mut out = String::new();
        let mut at = 0;
        while let Some((range, name, default)) = next_placeholder(&self.command, at) {
            out.push_str(&self.command[at..range.start]);
            out.push_str(
                values
                    .iter()
                    .find(|v| v.name == name)
                    .map_or(default, |v| v.value.as_str()),
            );
            at = range.end;
        }
        out.push_str(&self.command[at..]);
        out
    }

    pub fn problem(&self) -> Option<&'static str> {
        if self.name.trim().is_empty() {
            Some("Enter a name.")
        } else if self.command.trim().is_empty() {
            Some("Enter a command.")
        } else {
            None
        }
    }
}

#[derive(Serialize, Deserialize)]
struct File {
    format: String,
    version: u32,
    snippets: Vec<Snippet>,
}

#[derive(Debug, Default)]
pub struct SnippetStore {
    list: Vec<Snippet>,
    dirty: bool,
}

impl SnippetStore {
    /// Loads the file; a damaged one is set aside and reported.
    pub fn load(path: &Path) -> (Self, Vec<String>) {
        let text = match read_optional(path) {
            Ok(None) => return Default::default(),
            Ok(Some(t)) => t,
            Err(e) => return (Self::default(), vec![format!("{e:#}")]),
        };
        let problem = match serde_json::from_str::<File>(&text) {
            Ok(f) if crate::is_format(&f.format, FORMAT) && f.version <= VERSION => {
                let mut list = f.snippets;
                list.sort_by_key(|s| s.name.to_lowercase());
                return (Self { list, dirty: false }, Vec::new());
            }
            Ok(_) => "unknown format or a newer version".to_string(),
            Err(e) => e.to_string(),
        };
        let kept = quarantine(path)
            .map(|b| format!(" The file was kept as {}.", b.display()))
            .unwrap_or_default();
        (
            Self::default(),
            vec![format!("Snippets could not be loaded ({problem}).{kept}")],
        )
    }

    pub fn all(&self) -> &[Snippet] {
        &self.list
    }

    pub fn get(&self, id: Uuid) -> Option<&Snippet> {
        self.list.iter().find(|s| s.id == id)
    }

    /// Adds a snippet or replaces the one with its id.
    pub fn save(&mut self, mut s: Snippet) {
        s.name = s.name.trim().to_string();
        s.command = s.command.replace("\r\n", "\n").trim_end().to_string();
        self.list.retain(|o| o.id != s.id);
        self.list.push(s);
        self.list.sort_by_key(|s| s.name.to_lowercase());
        self.dirty = true;
    }

    pub fn remove(&mut self, id: Uuid) {
        self.list.retain(|s| s.id != id);
        self.dirty = true;
    }

    /// The file's new content if something changed since the last call.
    pub fn take_unsaved(&mut self) -> Option<serde_json::Result<String>> {
        std::mem::take(&mut self.dirty).then(|| {
            serde_json::to_string_pretty(&File {
                format: FORMAT.into(),
                version: VERSION,
                snippets: self.list.clone(),
            })
        })
    }
}

/// Where the snippets live, next to the sessions.
pub fn file_in(config_dir: &Path) -> PathBuf {
    config_dir.join("snippets.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snippet(command: &str) -> Snippet {
        Snippet {
            name: "x".into(),
            command: command.into(),
            ..Default::default()
        }
    }

    #[test]
    fn placeholders_are_filled_and_others_kept() {
        let s = snippet("systemctl {{action=restart}} {{ service }} && echo {{action}} {{.Names}}");
        let mut v = s.variables();
        let names: Vec<&str> = v.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(names, ["action", "service"]);
        assert_eq!(v[0].value, "restart");
        v[1].value = "{{action}}".into();
        assert_eq!(
            s.fill(&v),
            "systemctl restart {{action}} && echo restart {{.Names}}"
        );
        assert!(snippet("echo {{unfinished").variables().is_empty());
        assert!(snippet("{{é{{").variables().is_empty());
    }

    #[test]
    fn snippets_survive_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = file_in(dir.path());
        let mut store = SnippetStore::default();
        store.save(snippet("ls\r\npwd\n"));
        std::fs::write(&path, store.take_unsaved().unwrap().unwrap()).unwrap();
        assert!(store.take_unsaved().is_none());
        let (again, warnings) = SnippetStore::load(&path);
        assert!(warnings.is_empty());
        assert_eq!(again.all(), store.all());
        assert_eq!(again.all()[0].command, "ls\npwd");
    }

    #[test]
    fn a_damaged_file_is_set_aside() {
        let dir = tempfile::tempdir().unwrap();
        let path = file_in(dir.path());
        std::fs::write(&path, "{ not json").unwrap();
        let (store, warnings) = SnippetStore::load(&path);
        assert!(store.all().is_empty());
        assert_eq!(warnings.len(), 1);
        assert!(!path.exists());
    }
}
