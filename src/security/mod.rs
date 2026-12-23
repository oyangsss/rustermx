//! Credential storage (Phase 7).
//!
//! Secrets are saved only when the user ticks "Remember" in a password
//! prompt, and only to a secure backend:
//!
//! * the **OS credential store** — Windows Credential Manager, or the Secret
//!   Service (GNOME Keyring / KWallet) on Linux; or
//! * the **RustermX vault** — a file encrypted with a key derived from a
//!   master password ([`vault`]), for systems without a usable OS store.
//!
//! If neither is available the user is simply asked again on the next
//! connection: nothing is ever written in plain text. Session files only
//! record *which* secrets are saved ([`SecretKind`]), never the secrets.
//!
//! Each secret is stored under the account `"{session id}/{kind}"` in the
//! service `RustermX`, so it follows a session through renames and edits and
//! is removed with it.

pub mod crypto;
pub mod os_store;
pub mod vault;

pub use crate::core::session::SecretKind;
use crate::core::session::SessionConfig;
use crate::core::settings::CredentialStorage;
use crate::terminal::session::{ConnEvent, ConnSender, PromptAnswer, Secrets};
use std::sync::{Arc, OnceLock};
use uuid::Uuid;
use zeroize::Zeroizing;

/// Service name under which RustermX's secrets appear in the OS store.
pub const SERVICE: &str = "RustermX";

#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum StoreError {
    /// The vault is locked (or the OS store refused access).
    #[error("the credential store is locked")]
    Locked,
    #[error("{0}")]
    Failed(String),
}

/// A place secrets can be kept. Calls may block (D-Bus, file writes): call
/// them from a blocking task, not from async code or the UI loop.
pub trait SecretBackend: Send + Sync {
    /// Shown in the UI: "Remember in {name}".
    fn name(&self) -> &'static str;
    fn get(&self, account: &str) -> Result<Option<Zeroizing<String>>, StoreError>;
    fn set(&self, account: &str, secret: &str) -> Result<(), StoreError>;
    /// Removing a secret that does not exist is not an error.
    fn delete(&self, account: &str) -> Result<(), StoreError>;
}

pub fn account(session: Uuid, kind: SecretKind) -> String {
    format!("{session}/{}", kind.as_str())
}

/// What the credential settings currently allow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreStatus {
    /// Saving is turned off in Settings.
    Off,
    /// The OS store is still being opened (first second after start).
    Probing,
    Ready(&'static str),
    /// The vault is chosen but no master password has been set yet.
    NoMasterPassword,
    /// The vault exists but is locked.
    Locked,
    /// The OS store cannot be used (reason).
    Unavailable(String),
}

/// The app's handle to both backends.
pub struct Credentials {
    pub vault: Arc<vault::Vault>,
    os: Arc<OnceLock<Result<Arc<os_store::OsKeyring>, String>>>,
}

impl Credentials {
    /// Opens the OS store on a background thread (a D-Bus connection on
    /// Linux must not delay the first frame).
    pub fn new(vault_path: std::path::PathBuf) -> Self {
        let os = Arc::new(OnceLock::new());
        let slot = os.clone();
        let spawned = std::thread::Builder::new()
            .name("rustermx-keyring".into())
            .spawn(move || {
                let r = os_store::OsKeyring::open().map(Arc::new);
                if let Err(e) = &r {
                    tracing::warn!("OS credential store unavailable: {e}");
                }
                let _ = slot.set(r);
            });
        if let Err(e) = spawned {
            let _ = os.set(Err(format!("could not start: {e}")));
        }
        Self {
            vault: Arc::new(vault::Vault::new(vault_path)),
            os,
        }
    }

    /// A handle with no OS store (tests).
    pub fn without_os_store(vault: vault::Vault) -> Self {
        let os = Arc::new(OnceLock::new());
        let _ = os.set(Err("disabled".into()));
        Self {
            vault: Arc::new(vault),
            os,
        }
    }

    pub fn status(&self, choice: CredentialStorage) -> StoreStatus {
        match choice {
            CredentialStorage::Never => StoreStatus::Off,
            CredentialStorage::OsStore => match self.os.get() {
                None => StoreStatus::Probing,
                Some(Ok(s)) => StoreStatus::Ready(s.name()),
                Some(Err(e)) => StoreStatus::Unavailable(e.clone()),
            },
            CredentialStorage::Vault => {
                if !self.vault.exists() {
                    StoreStatus::NoMasterPassword
                } else if self.vault.is_unlocked() {
                    StoreStatus::Ready(self.vault.name())
                } else {
                    StoreStatus::Locked
                }
            }
        }
    }

    /// The backend secrets can be read from and saved to right now.
    pub fn backend(&self, choice: CredentialStorage) -> Option<Arc<dyn SecretBackend>> {
        match choice {
            CredentialStorage::Never => None,
            CredentialStorage::OsStore => match self.os.get() {
                Some(Ok(s)) => Some(s.clone() as Arc<dyn SecretBackend>),
                _ => None,
            },
            CredentialStorage::Vault => self
                .vault
                .is_unlocked()
                .then(|| self.vault.clone() as Arc<dyn SecretBackend>),
        }
    }
}

/// Deletes every saved secret of a session, off the UI thread.
pub fn forget_session(backend: Arc<dyn SecretBackend>, id: Uuid, kinds: Vec<SecretKind>) {
    if kinds.is_empty() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("rustermx-forget".into())
        .spawn(move || {
            for k in kinds {
                if let Err(e) = backend.delete(&account(id, k)) {
                    tracing::warn!("could not delete a saved {} of a session: {e}", k.as_str());
                }
            }
        });
}

// ----- use from connection tasks ------------------------------------------------

/// A saved-secret change made by a connection, applied to the session list
/// by the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialUpdate {
    pub session: Uuid,
    pub kind: SecretKind,
    pub saved: bool,
    /// Saving failed (the secret was still used for this connection).
    pub error: Option<String>,
}

/// One secret a connection may need: where it is cached for the tab and
/// where it may be saved.
pub struct Slot {
    cache_key: String,
    session: Uuid,
    kind: SecretKind,
    saved: bool,
}

/// Where a recalled secret came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Typed earlier in this tab.
    Memory,
    /// Read from the credential store.
    Store,
}

impl Slot {
    pub fn new(cache_key: String, cfg: &SessionConfig, kind: SecretKind) -> Self {
        Self {
            cache_key,
            session: cfg.id,
            kind,
            saved: cfg.saved_secrets.contains(&kind),
        }
    }

    fn backend(&self, secrets: &Secrets) -> Option<Arc<dyn SecretBackend>> {
        secrets.lock().ok().and_then(|c| c.store.clone())
    }

    /// The secret typed earlier in this tab, or else the saved one.
    pub async fn recall(&self, secrets: &Secrets) -> Option<(Zeroizing<String>, Origin)> {
        if let Some(v) = secrets.lock().ok().and_then(|c| c.get(&self.cache_key)) {
            return Some((v, Origin::Memory));
        }
        if !self.saved {
            return None;
        }
        let backend = self.backend(secrets)?;
        let acc = account(self.session, self.kind);
        let got = tokio::task::spawn_blocking(move || backend.get(&acc))
            .await
            .ok()?;
        match got {
            Ok(Some(v)) => Some((v, Origin::Store)),
            Ok(None) => None,
            Err(e) => {
                tracing::warn!("reading a saved {}: {e}", self.kind.as_str());
                None
            }
        }
    }

    /// Should the prompt offer "Remember"? `Some(default)` when a store is
    /// usable; ticked by default if this secret was saved before.
    pub fn offer_remember(&self, secrets: &Secrets) -> Option<bool> {
        self.backend(secrets).map(|_| self.saved)
    }

    /// The secret worked. It is kept for the tab, and saved or removed from
    /// the store as the user chose (`remember` is `None` when the user was
    /// not asked, e.g. the secret came from memory or the store).
    pub async fn accepted(
        &self,
        secrets: &Secrets,
        events: &ConnSender,
        value: &Zeroizing<String>,
        remember: Option<bool>,
    ) {
        if let Ok(mut c) = secrets.lock() {
            c.put(self.cache_key.clone(), value.clone());
        }
        let Some(remember) = remember else {
            return;
        };
        if !remember && !self.saved {
            return;
        }
        let Some(backend) = self.backend(secrets) else {
            return;
        };
        let acc = account(self.session, self.kind);
        let secret = value.clone();
        let result = tokio::task::spawn_blocking(move || {
            if remember {
                backend.set(&acc, &secret)
            } else {
                backend.delete(&acc)
            }
        })
        .await
        .unwrap_or_else(|e| Err(StoreError::Failed(e.to_string())));
        let update = match result {
            Ok(()) => CredentialUpdate {
                session: self.session,
                kind: self.kind,
                saved: remember,
                error: None,
            },
            Err(e) => CredentialUpdate {
                session: self.session,
                kind: self.kind,
                saved: self.saved,
                error: Some(e.to_string()),
            },
        };
        events.send(ConnEvent::Credential(update));
    }

    /// The secret was refused: drop it from the tab's memory. A saved copy
    /// is kept until a working one replaces it (a refusal can be temporary).
    pub fn rejected(&self, secrets: &Secrets) {
        if let Ok(mut c) = secrets.lock() {
            c.forget(&self.cache_key);
        }
    }
}

/// In-memory backend for tests.
#[derive(Default)]
pub struct MemoryBackend {
    map: std::sync::Mutex<std::collections::HashMap<String, Zeroizing<String>>>,
}

impl SecretBackend for MemoryBackend {
    fn name(&self) -> &'static str {
        "memory"
    }
    fn get(&self, account: &str) -> Result<Option<Zeroizing<String>>, StoreError> {
        Ok(self.map.lock().expect("lock").get(account).cloned())
    }
    fn set(&self, account: &str, secret: &str) -> Result<(), StoreError> {
        self.map
            .lock()
            .expect("lock")
            .insert(account.into(), Zeroizing::new(secret.into()));
        Ok(())
    }
    fn delete(&self, account: &str) -> Result<(), StoreError> {
        self.map.lock().expect("lock").remove(account);
        Ok(())
    }
}

/// Unpacks the answer to a `Secret` prompt: the secret and, if "Remember"
/// was offered, the user's choice.
pub fn secret_answer(
    answer: PromptAnswer,
    offered: Option<bool>,
) -> Option<(Zeroizing<String>, Option<bool>)> {
    match answer {
        PromptAnswer::Secret { value, remember } => Some((value, offered.map(|_| remember))),
        PromptAnswer::Values(mut v) if !v.is_empty() => Some((v.swap_remove(0), None)),
        _ => None,
    }
}

/// A secret value whose `Debug` output is redacted, for structures that
/// derive `Debug` (export bundles, import reports). Wiped when dropped.
#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct SecretString(pub Zeroizing<String>);

impl SecretString {
    pub fn new(s: String) -> Self {
        Self(Zeroizing::new(s))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for SecretString {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretString(***)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::crypto::KdfParams;

    #[test]
    fn status_and_backend_follow_the_vault() {
        let dir = tempfile::tempdir().unwrap();
        let c = Credentials::without_os_store(vault::Vault::with_params(
            dir.path().join("v.vault"),
            KdfParams::TEST,
        ));
        assert_eq!(c.status(CredentialStorage::Never), StoreStatus::Off);
        assert!(c.backend(CredentialStorage::Never).is_none());
        assert!(matches!(
            c.status(CredentialStorage::OsStore),
            StoreStatus::Unavailable(_)
        ));
        assert!(c.backend(CredentialStorage::OsStore).is_none());
        assert_eq!(
            c.status(CredentialStorage::Vault),
            StoreStatus::NoMasterPassword
        );
        c.vault.create("master-pass").unwrap();
        assert!(matches!(
            c.status(CredentialStorage::Vault),
            StoreStatus::Ready(_)
        ));
        let b = c.backend(CredentialStorage::Vault).unwrap();
        b.set(&account(Uuid::nil(), SecretKind::Password), "pw")
            .unwrap();
        c.vault.lock();
        assert_eq!(c.status(CredentialStorage::Vault), StoreStatus::Locked);
        assert!(c.backend(CredentialStorage::Vault).is_none());
    }

    #[test]
    fn secret_string_debug_is_redacted() {
        let s = SecretString::new("hunter2".into());
        assert_eq!(format!("{s:?}"), "SecretString(***)");
        assert_eq!(
            account(Uuid::nil(), SecretKind::ProxyPassword),
            "00000000-0000-0000-0000-000000000000/proxy-password"
        );
    }
}
