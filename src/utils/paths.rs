//! Locations of configuration and data files.
//!
//! Normal installs use the platform conventions
//! (`%APPDATA%\NexTerm\NexTerm\config` on Windows, `~/.config/nexterm` on
//! Linux). A *portable* install is detected by a file named
//! `nexterm.portable` next to the executable; everything is then stored in a
//! `data` folder beside the binary, which is what the portable ZIP ships.

use anyhow::{anyhow, Result};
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
        let dirs = directories::ProjectDirs::from("io", "NexTerm", "NexTerm")
            .ok_or_else(|| anyhow!("could not determine the user's home directory"))?;
        Ok(Self {
            config_dir: dirs.config_dir().to_path_buf(),
            data_dir: dirs.data_dir().to_path_buf(),
            portable: false,
        })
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
    dir.join("nexterm.portable")
        .exists()
        .then(|| dir.to_path_buf())
}
