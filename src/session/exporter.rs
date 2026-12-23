//! RustermX backup / export format (`*.rustermx.json`).
//!
//! ```json
//! { "format": "rustermx.export", "version": 1,
//!   "app_version": "0.1.0", "exported_at": 1760000000,
//!   "sessions": [...], "groups": [...], "themes": [...],
//!   "settings": { ... } }      // optional
//! ```
//! Secrets are never part of an export: sessions only carry *where* a
//! secret lives, and credentials held in this machine's OS keyring are
//! marked `requires_input` because they cannot travel with the file.

use crate::core::session::{group_is_within, now_unix, CredentialState, SecretKind, SessionConfig};
use crate::core::settings::AppSettings;
use crate::security::crypto::{self, CryptoError, DerivedKey, KdfParams};
use crate::security::SecretString;
use crate::session::manager::SessionStore;
use crate::themes::manager::ThemeManager;
use crate::themes::palette::TerminalTheme;
use crate::utils::fs::write_atomic;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use uuid::Uuid;
use zeroize::Zeroizing;

pub const EXPORT_FORMAT: &str = "rustermx.export";
pub const EXPORT_VERSION: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error("the file is not valid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("the file is not a RustermX export")]
    NotRustermX,
    #[error("the file was created by a newer RustermX (format version {0})")]
    Newer(u64),
    #[error("wrong passphrase, or the file is damaged")]
    WrongPassphrase,
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExportSelection {
    All,
    Group(String),
    Sessions(Vec<Uuid>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportBundle {
    pub format: String,
    pub version: u32,
    #[serde(default)]
    pub app_version: String,
    #[serde(default)]
    pub exported_at: u64,
    #[serde(default)]
    pub sessions: Vec<SessionConfig>,
    #[serde(default)]
    pub groups: Vec<String>,
    #[serde(default)]
    pub themes: Vec<TerminalTheme>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<AppSettings>,
    /// Saved passwords and passphrases, keyed `"{session id}/{kind}"`.
    /// Only ever present inside an encrypted export (see [`seal_export`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub secrets: BTreeMap<String, SecretString>,
    /// Problems found while reading (not serialized).
    #[serde(skip)]
    pub warnings: Vec<String>,
}

pub fn build_export(
    store: &SessionStore,
    selection: &ExportSelection,
    themes: &[TerminalTheme],
    settings: Option<&AppSettings>,
) -> ExportBundle {
    let mut sessions: Vec<SessionConfig> = match selection {
        ExportSelection::All => store.all().to_vec(),
        ExportSelection::Group(g) => store
            .all()
            .iter()
            .filter(|s| group_is_within(&s.group, g))
            .cloned()
            .collect(),
        ExportSelection::Sessions(ids) => ids
            .iter()
            .filter_map(|id| store.get(*id))
            .cloned()
            .collect(),
    };
    for s in &mut sessions {
        s.clear_saved_secrets();
    }
    let groups = match selection {
        ExportSelection::All => store.explicit_groups().map(str::to_string).collect(),
        ExportSelection::Group(g) => store
            .groups()
            .into_iter()
            .filter(|p| group_is_within(p, g))
            .collect(),
        ExportSelection::Sessions(_) => Vec::new(),
    };
    ExportBundle {
        format: EXPORT_FORMAT.into(),
        version: EXPORT_VERSION,
        app_version: crate::APP_VERSION.into(),
        exported_at: now_unix(),
        sessions,
        groups,
        themes: themes.to_vec(),
        settings: settings.cloned(),
        secrets: BTreeMap::new(),
        warnings: Vec::new(),
    }
}

/// Writes a plain (unencrypted) export. Refuses a bundle carrying secrets:
/// those may only leave the machine through [`seal_export`].
pub fn write_export(bundle: &ExportBundle, path: &Path) -> Result<(), ExportError> {
    if !bundle.secrets.is_empty() {
        return Err(anyhow::anyhow!("secrets can only be written to an encrypted export").into());
    }
    let json = serde_json::to_string_pretty(bundle)?;
    write_atomic(path, json.as_bytes())?;
    Ok(())
}

pub fn read_export(path: &Path) -> Result<ExportBundle, ExportError> {
    let text = std::fs::read_to_string(path)?;
    parse_export(&text)
}

/// File signature of an encrypted export (`*.rxbackup`).
pub const SECURE_MAGIC: &[u8; 8] = b"NXEXPRT1";

/// Shortest passphrase accepted for an encrypted export.
pub const MIN_PASSPHRASE_LEN: usize = 8;

/// Is this file an encrypted RustermX export?
pub fn is_encrypted(data: &[u8]) -> bool {
    crypto::has_magic(SECURE_MAGIC, data)
}

/// Encrypts a whole export, saved secrets included, with a passphrase
/// (Argon2id + ChaCha20-Poly1305, see [`crate::security::crypto`]).
pub fn seal_export(
    bundle: &ExportBundle,
    passphrase: &str,
    params: KdfParams,
) -> Result<Vec<u8>, ExportError> {
    if passphrase.chars().count() < MIN_PASSPHRASE_LEN {
        return Err(anyhow::anyhow!(
            "the passphrase must be at least {MIN_PASSPHRASE_LEN} characters"
        )
        .into());
    }
    let json = Zeroizing::new(serde_json::to_vec(bundle)?);
    let key = DerivedKey::new(passphrase, params).map_err(anyhow::Error::from)?;
    Ok(key.seal(SECURE_MAGIC, &json).map_err(anyhow::Error::from)?)
}

/// Decrypts an encrypted export, secrets included.
pub fn open_export(data: &[u8], passphrase: &str) -> Result<ExportBundle, ExportError> {
    let (_, plain) =
        crypto::open_with_password(SECURE_MAGIC, passphrase, data).map_err(|e| match e {
            CryptoError::WrongPassword => ExportError::WrongPassphrase,
            CryptoError::Newer => ExportError::Newer(0),
            _ => ExportError::NotRustermX,
        })?;
    let text = std::str::from_utf8(&plain).map_err(|_| ExportError::NotRustermX)?;
    let mut bundle = parse_export(text)?;
    let root: Value = serde_json::from_str(text)?;
    if let Some(m) = root.get("secrets").and_then(Value::as_object) {
        bundle.secrets = m
            .iter()
            .filter_map(|(k, v)| Some((k.clone(), SecretString::new(v.as_str()?.to_string()))))
            .collect();
    }
    Ok(bundle)
}

/// Splits an account `"{session id}/{kind}"` (see
/// [`crate::security::account`]).
fn parse_account(account: &str) -> Option<(Uuid, SecretKind)> {
    let (id, kind) = account.split_once('/')?;
    let id = Uuid::parse_str(id).ok()?;
    let kind = SecretKind::ALL.into_iter().find(|k| k.as_str() == kind)?;
    Some((id, kind))
}

/// Tolerant parser: unreadable sessions/themes/settings are skipped with a
/// warning instead of failing the whole import.
pub fn parse_export(text: &str) -> Result<ExportBundle, ExportError> {
    let root: Value = serde_json::from_str(text)?;
    let obj = root.as_object().ok_or(ExportError::NotRustermX)?;
    let format = obj.get("format").and_then(Value::as_str);
    if !format.is_some_and(|f| crate::is_format(f, EXPORT_FORMAT)) {
        return Err(ExportError::NotRustermX);
    }
    let version = obj.get("version").and_then(Value::as_u64).unwrap_or(0);
    if version > EXPORT_VERSION as u64 {
        return Err(ExportError::Newer(version));
    }
    let mut warnings = Vec::new();
    let list = |key: &str| -> Vec<Value> {
        obj.get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };

    let mut sessions = Vec::new();
    let mut bad = 0;
    for v in list("sessions") {
        match crate::core::session::session_from_value(v) {
            Ok(s) => sessions.push(s),
            Err(_) => bad += 1,
        }
    }
    if bad > 0 {
        warnings.push(format!("{bad} session(s) in the file could not be read."));
    }

    let mut themes = Vec::new();
    let mut bad = 0;
    for v in list("themes") {
        match serde_json::from_value::<TerminalTheme>(v) {
            Ok(t) => themes.push(t),
            Err(_) => bad += 1,
        }
    }
    if bad > 0 {
        warnings.push(format!("{bad} theme(s) in the file could not be read."));
    }

    let settings = match obj.get("settings") {
        None | Some(Value::Null) => None,
        Some(v) => match serde_json::from_value::<AppSettings>(v.clone()) {
            Ok(s) => Some(s),
            Err(_) => {
                warnings.push("The settings in the file could not be read.".into());
                None
            }
        },
    };

    Ok(ExportBundle {
        format: EXPORT_FORMAT.into(),
        version: version as u32,
        app_version: obj
            .get("app_version")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .into(),
        exported_at: obj.get("exported_at").and_then(Value::as_u64).unwrap_or(0),
        sessions,
        groups: list("groups")
            .into_iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        themes,
        settings,
        // Secrets are only accepted from an encrypted export.
        secrets: BTreeMap::new(),
        warnings,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImportOptions {
    pub skip_duplicates: bool,
    pub import_themes: bool,
    pub import_settings: bool,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            skip_duplicates: true,
            import_themes: true,
            import_settings: false,
        }
    }
}

#[derive(Debug, Default)]
pub struct ImportReport {
    pub added: usize,
    pub duplicates_skipped: usize,
    pub needs_credentials: usize,
    pub themes_added: usize,
    pub theme_errors: usize,
    /// Settings to apply, when requested and present.
    pub settings: Option<AppSettings>,
    /// Secrets from an encrypted export, by the id the session got here;
    /// the app moves them into the credential store.
    pub secrets: Vec<(Uuid, SecretKind, SecretString)>,
}

impl ImportReport {
    pub fn summary(&self) -> String {
        let mut parts = vec![format!("{} session(s) imported", self.added)];
        if self.duplicates_skipped > 0 {
            parts.push(format!("{} duplicate(s) skipped", self.duplicates_skipped));
        }
        if self.needs_credentials > 0 {
            parts.push(format!("{} need credentials", self.needs_credentials));
        }
        if self.themes_added > 0 {
            parts.push(format!("{} theme(s) added", self.themes_added));
        }
        if self.theme_errors > 0 {
            parts.push(format!("{} theme(s) failed", self.theme_errors));
        }
        if self.settings.is_some() {
            parts.push("settings restored".into());
        }
        parts.join(", ")
    }
}

/// `true` for each bundle session that already exists in `store`.
pub fn duplicate_flags(store: &SessionStore, bundle: &ExportBundle) -> Vec<bool> {
    bundle
        .sessions
        .iter()
        .map(|s| store.contains(s.id) || store.find_duplicate(s).is_some())
        .collect()
}

pub fn apply_import(
    store: &mut SessionStore,
    themes: &mut ThemeManager,
    bundle: ExportBundle,
    opts: ImportOptions,
) -> ImportReport {
    let mut report = ImportReport::default();
    for g in &bundle.groups {
        store.add_group(g);
    }

    // First pass: decide which sessions to add and give them final ids.
    let mut id_map: HashMap<Uuid, Uuid> = HashMap::new();
    let mut to_add = Vec::new();
    for mut s in bundle.sessions {
        let is_dup = store.contains(s.id) || store.find_duplicate(&s).is_some();
        if is_dup && opts.skip_duplicates {
            // Jump-host references to a skipped duplicate resolve to the
            // existing session when ids match.
            if store.contains(s.id) {
                id_map.insert(s.id, s.id);
            }
            report.duplicates_skipped += 1;
            continue;
        }
        let old = s.id;
        if store.contains(s.id) || id_map.values().any(|v| *v == s.id) {
            s.id = Uuid::new_v4();
        }
        id_map.insert(old, s.id);
        to_add.push((old, s));
    }

    // Second pass: remap jump hosts, then insert.
    // Secrets (encrypted exports only), by the id they had in the file.
    let mut secrets: HashMap<Uuid, Vec<(SecretKind, SecretString)>> = HashMap::new();
    for (account, value) in bundle.secrets {
        if let Some((id, kind)) = parse_account(&account) {
            secrets.entry(id).or_default().push((kind, value));
        }
    }
    for (old, mut s) in to_add {
        s.jump_host = s.jump_host.and_then(|j| {
            id_map
                .get(&j)
                .copied()
                .or_else(|| store.contains(j).then_some(j))
        });
        s.clear_saved_secrets();
        match secrets.remove(&old) {
            Some(list) => {
                // Saved by the app once they are in the credential store.
                for (kind, value) in list {
                    report.secrets.push((s.id, kind, value));
                }
            }
            None if s.credential == CredentialState::RequiresInput => {
                report.needs_credentials += 1;
            }
            None => {}
        }
        store.add(s);
        report.added += 1;
    }

    if opts.import_themes {
        for t in bundle.themes {
            match themes.import_theme(t) {
                Ok(_) => report.themes_added += 1,
                Err(e) => {
                    tracing::warn!("theme import failed: {e}");
                    report.theme_errors += 1;
                }
            }
        }
    }
    if opts.import_settings {
        report.settings = bundle.settings.map(|mut s| {
            s.sanitize();
            s
        });
    }
    report
}
