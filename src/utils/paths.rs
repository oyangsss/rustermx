//! Locations of configuration and data files.
//!
//! Normal installs use the platform conventions
//! (`%APPDATA%\RustermX\RustermX\config` on Windows, `~/.config/rustermx` on
//! Linux). A *portable* install is detected by a file named
//! `rustermx.portable` next to the executable; everything is then stored in a
//! `data` folder beside the binary, which is what the portable ZIP ships.
//!
//! The application was called NexTerm before. [`AppPaths::adopt_old`] copies
//! what that version left, once.

use anyhow::{anyhow, Context, Result};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub portable: bool,
}

impl AppPaths {
    pub fn discover() -> Result<Self> {
        if let Some(dir) = portable_root() {
            return Ok(Self::at(&dir.join("data"), true));
        }
        Self::installed(crate::APP_NAME)
    }

    fn installed(name: &str) -> Result<Self> {
        let dirs = directories::ProjectDirs::from("io", name, name)
            .ok_or_else(|| anyhow!("could not determine the user's home directory"))?;
        Ok(Self {
            config_dir: dirs.config_dir().to_path_buf(),
            data_dir: dirs.data_dir().to_path_buf(),
            portable: false,
        })
    }

    /// Before the first start under the new name: copies the settings and
    /// data of NexTerm. The old folders stay as they are. If a copy fails,
    /// the old folders are used, and the next start tries again.
    pub fn adopt_old(self) -> Self {
        match (self.portable, Self::installed(crate::OLD_NAME)) {
            (false, Ok(old)) => self.adopt(old),
            _ => self,
        }
    }

    fn adopt(self, old: Self) -> Self {
        // The settings are copied last: once they are there, all is.
        if self.config_dir.exists() || !old.config_dir.is_dir() {
            return self;
        }
        let copied = copy_new(&old.data_dir, &self.data_dir)
            .and_then(|()| copy_new(&old.config_dir, &self.config_dir));
        match copied {
            Ok(()) => {
                tracing::info!("settings and sessions of {} were copied", crate::OLD_NAME);
                self
            }
            Err(e) => {
                tracing::warn!("still using the folders of {}: {e:#}", crate::OLD_NAME);
                old
            }
        }
    }

    /// Creates the folders, readable by this user only (Linux; on Windows the
    /// profile folder already is).
    pub fn make_private(&self) {
        for dir in [&self.config_dir, &self.data_dir] {
            if let Err(e) = private_dir(dir) {
                tracing::warn!("{}: {e}", dir.display());
            }
        }
    }

    /// Everything below a single root (portable mode and tests).
    pub fn at(root: &Path, portable: bool) -> Self {
        Self {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            portable,
        }
    }

    pub fn settings_file(&self) -> PathBuf {
        self.config_dir.join("settings.toml")
    }
    pub fn sessions_file(&self) -> PathBuf {
        self.config_dir.join("sessions.json")
    }
    pub fn state_file(&self) -> PathBuf {
        self.data_dir.join("state.json")
    }
    pub fn themes_dir(&self) -> PathBuf {
        self.config_dir.join("themes")
    }
    /// Used by the SSH engine (Phase 2) for host-key verification.
    pub fn known_hosts_file(&self) -> PathBuf {
        self.config_dir.join("known_hosts")
    }
    /// Copies of server files that are being edited.
    pub fn edits_dir(&self) -> PathBuf {
        self.data_dir.join("edits")
    }
    pub fn logs_dir(&self) -> PathBuf {
        self.data_dir.join("logs")
    }
    /// Master-password vault (encrypted; only present once a master
    /// password has been set).
    pub fn vault_file(&self) -> PathBuf {
        self.config_dir.join("credentials.vault")
    }
}

fn portable_root() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    // Also the marker of a portable copy from before the new name.
    ["rustermx.portable", "nexterm.portable"]
        .iter()
        .any(|m| dir.join(m).exists())
        .then(|| dir.to_path_buf())
}

fn private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Copies the folder `from` to `to` unless that exists. It appears there
/// complete or not at all.
fn copy_new(from: &Path, to: &Path) -> Result<()> {
    if to.exists() || !from.is_dir() {
        return Ok(());
    }
    let mut part = to.as_os_str().to_owned();
    part.push(format!(".{}.part", std::process::id()));
    let part = PathBuf::from(part);
    let done = copy_tree(from, &part).and_then(|()| std::fs::rename(&part, to));
    if done.is_err() {
        let _ = std::fs::remove_dir_all(&part);
    }
    done.with_context(|| format!("could not copy {}", from.display()))
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let path = entry?.path();
        let Some(name) = path.file_name() else {
            continue;
        };
        if path.is_dir() {
            copy_tree(&path, &to.join(name))?;
        } else {
            // Keeps the permissions of the file.
            std::fs::copy(&path, to.join(name))?;
        }
    }
    std::fs::set_permissions(to, std::fs::metadata(from)?.permissions())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_folders_are_copied_once_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let old = AppPaths::at(&dir.path().join("old"), false);
        let new = AppPaths::at(&dir.path().join("new"), false);
        // Nothing there: a fresh start in the new place.
        let p = new.clone().adopt(old.clone());
        assert_eq!(p.config_dir, new.config_dir);
        assert!(!new.config_dir.exists());

        std::fs::create_dir_all(old.themes_dir()).unwrap();
        std::fs::create_dir_all(old.edits_dir().join("x")).unwrap();
        std::fs::write(old.sessions_file(), "one").unwrap();
        std::fs::write(old.vault_file(), b"\0secret").unwrap();
        std::fs::write(old.themes_dir().join("custom-a.json"), "t").unwrap();
        std::fs::write(old.edits_dir().join("x/f"), "unsent").unwrap();
        let p = new.clone().adopt(old.clone());
        assert_eq!(p.config_dir, new.config_dir);
        assert_eq!(std::fs::read(new.vault_file()).unwrap(), b"\0secret");
        assert!(new.themes_dir().join("custom-a.json").exists());
        assert!(new.edits_dir().join("x/f").exists());
        assert!(old.sessions_file().exists(), "the old files stay");

        // Later changes are not overwritten.
        std::fs::write(new.sessions_file(), "two").unwrap();
        new.clone().adopt(old);
        assert_eq!(std::fs::read_to_string(new.sessions_file()).unwrap(), "two");
    }

    #[test]
    fn a_failed_copy_uses_the_old_folders() {
        let dir = tempfile::tempdir().unwrap();
        let old = AppPaths::at(&dir.path().join("old"), false);
        std::fs::create_dir_all(&old.config_dir).unwrap();
        // The new place cannot be created: a file is in the way.
        std::fs::write(dir.path().join("new"), "").unwrap();
        let new = AppPaths::at(&dir.path().join("new"), false);
        assert_eq!(new.adopt(old.clone()).config_dir, old.config_dir);
    }
}
