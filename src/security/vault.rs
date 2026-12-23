//! The master-password vault: RustermX's own encrypted credential store, for
//! systems without a usable OS credential store (or users who prefer one
//! password over the OS keyring, e.g. in portable mode).
//!
//! The vault file holds a JSON map `account → secret`, sealed with a key
//! derived from the master password (see [`crypto`]). The master password is
//! never stored or kept in memory: unlocking derives the key, and locking
//! wipes the key and the decrypted entries. With no master password set
//! there is no vault file at all.

use super::crypto::{self, CryptoError, DerivedKey, KdfParams};
use super::{SecretBackend, StoreError};
use crate::utils::fs::write_atomic;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use zeroize::Zeroizing;

const MAGIC: &[u8; 8] = b"NXVAULT1";

/// Shortest master password accepted.
pub const MIN_MASTER_LEN: usize = 8;

#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error("no master password has been set")]
    Missing,
    #[error("a master password is already set")]
    Exists,
    #[error("wrong master password")]
    WrongPassword,
    #[error("the master password must be at least {MIN_MASTER_LEN} characters")]
    TooShort,
    #[error("the vault file is damaged or not a RustermX vault ({0})")]
    Corrupt(String),
    #[error(transparent)]
    Io(#[from] anyhow::Error),
}

type Entries = BTreeMap<String, Zeroizing<String>>;

struct Unlocked {
    key: DerivedKey,
    entries: Entries,
}

pub struct Vault {
    path: PathBuf,
    params: KdfParams,
    open: Mutex<Option<Unlocked>>,
}

impl std::fmt::Debug for Vault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Vault")
            .field("path", &self.path)
            .field("unlocked", &self.is_unlocked())
            .finish()
    }
}

impl Vault {
    pub fn new(path: PathBuf) -> Self {
        Self::with_params(path, KdfParams::default())
    }

    /// Custom key-derivation cost (tests use a cheap one).
    pub fn with_params(path: PathBuf, params: KdfParams) -> Self {
        Self {
            path,
            params,
            open: Mutex::new(None),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Has a master password been set?
    pub fn exists(&self) -> bool {
        self.path.is_file()
    }

    pub fn is_unlocked(&self) -> bool {
        self.open.lock().map(|g| g.is_some()).unwrap_or(false)
    }

    /// Number of secrets held (only known while unlocked).
    pub fn entry_count(&self) -> Option<usize> {
        self.open
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|u| u.entries.len()))
    }

    /// Sets the master password, creating an empty vault (unlocked).
    pub fn create(&self, master: &str) -> Result<(), VaultError> {
        if self.exists() {
            return Err(VaultError::Exists);
        }
        check_strength(master)?;
        let key = DerivedKey::new(master, self.params).map_err(crypto_err)?;
        let u = Unlocked {
            key,
            entries: Entries::new(),
        };
        write(&self.path, &u.key, &u.entries)?;
        *self.guard() = Some(u);
        Ok(())
    }

    /// Checks the master password and keeps the vault open until
    /// [`lock`](Self::lock).
    pub fn unlock(&self, master: &str) -> Result<(), VaultError> {
        let data = std::fs::read(&self.path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                VaultError::Missing
            } else {
                VaultError::Io(anyhow::anyhow!("reading {}: {e}", self.path.display()))
            }
        })?;
        let (key, plain) = crypto::open_with_password(MAGIC, master, &data).map_err(crypto_err)?;
        let entries = parse(&plain)?;
        *self.guard() = Some(Unlocked { key, entries });
        Ok(())
    }

    /// Only verifies the master password (the lock screen); does not change
    /// whether the vault is open.
    pub fn verify(&self, master: &str) -> Result<(), VaultError> {
        let data = std::fs::read(&self.path).map_err(|_| VaultError::Missing)?;
        crypto::open_with_password(MAGIC, master, &data)
            .map(|_| ())
            .map_err(crypto_err)
    }

    /// Wipes the key and the decrypted secrets from memory.
    pub fn lock(&self) {
        *self.guard() = None;
    }

    /// Re-encrypts every secret under a new master password.
    pub fn change_password(&self, old: &str, new: &str) -> Result<(), VaultError> {
        check_strength(new)?;
        self.unlock(old)?;
        let mut g = self.guard();
        let u = g.as_mut().ok_or(VaultError::Missing)?;
        let key = DerivedKey::new(new, self.params).map_err(crypto_err)?;
        let next = Unlocked {
            key,
            entries: u.entries.clone(),
        };
        write(&self.path, &next.key, &next.entries)?;
        *u = next;
        Ok(())
    }

    /// Removes the master password and every secret in the vault.
    pub fn destroy(&self, master: &str) -> Result<(), VaultError> {
        self.verify(master)?;
        self.lock();
        std::fs::remove_file(&self.path)
            .map_err(|e| VaultError::Io(anyhow::anyhow!("deleting the vault: {e}")))?;
        Ok(())
    }

    fn guard(&self) -> std::sync::MutexGuard<'_, Option<Unlocked>> {
        // A panic while holding the lock cannot leave the map half-written
        // (every change is a single insert/remove), so poisoning is ignored.
        self.open.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn change(&self, f: impl FnOnce(&mut Entries)) -> Result<(), StoreError> {
        let mut g = self.guard();
        let u = g.as_mut().ok_or(StoreError::Locked)?;
        let mut next = u.entries.clone();
        f(&mut next);
        write(&self.path, &u.key, &next).map_err(|e| StoreError::Failed(e.to_string()))?;
        u.entries = next;
        Ok(())
    }
}

impl SecretBackend for Vault {
    fn name(&self) -> &'static str {
        "the RustermX vault"
    }

    fn get(&self, account: &str) -> Result<Option<Zeroizing<String>>, StoreError> {
        let g = self.guard();
        let u = g.as_ref().ok_or(StoreError::Locked)?;
        Ok(u.entries.get(account).cloned())
    }

    fn set(&self, account: &str, secret: &str) -> Result<(), StoreError> {
        self.change(|e| {
            e.insert(account.to_string(), Zeroizing::new(secret.to_string()));
        })
    }

    fn delete(&self, account: &str) -> Result<(), StoreError> {
        self.change(|e| {
            e.remove(account);
        })
    }
}

fn check_strength(master: &str) -> Result<(), VaultError> {
    if master.chars().count() < MIN_MASTER_LEN {
        return Err(VaultError::TooShort);
    }
    Ok(())
}

fn crypto_err(e: CryptoError) -> VaultError {
    match e {
        CryptoError::WrongPassword => VaultError::WrongPassword,
        other => VaultError::Corrupt(other.to_string()),
    }
}

fn parse(plain: &[u8]) -> Result<Entries, VaultError> {
    let map: BTreeMap<String, String> =
        serde_json::from_slice(plain).map_err(|e| VaultError::Corrupt(e.to_string()))?;
    Ok(map
        .into_iter()
        .map(|(k, v)| (k, Zeroizing::new(v)))
        .collect())
}

fn write(path: &Path, key: &DerivedKey, entries: &Entries) -> Result<(), VaultError> {
    let plain: BTreeMap<&str, &str> = entries
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let json = Zeroizing::new(serde_json::to_vec(&plain).map_err(anyhow::Error::from)?);
    let sealed = key.seal(MAGIC, &json).map_err(crypto_err)?;
    write_atomic(path, &sealed)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vault(dir: &Path) -> Vault {
        Vault::with_params(dir.join("v.vault"), KdfParams::TEST)
    }

    #[test]
    fn lifecycle() {
        let dir = tempfile::tempdir().unwrap();
        let v = vault(dir.path());
        assert!(!v.exists());
        assert!(matches!(v.unlock("whatever1"), Err(VaultError::Missing)));
        assert!(matches!(v.create("short"), Err(VaultError::TooShort)));
        v.create("master-pass").unwrap();
        assert!(v.exists() && v.is_unlocked());
        assert!(matches!(v.create("master-pass"), Err(VaultError::Exists)));

        v.set("a/password", "s3cret").unwrap();
        v.set("b/passphrase", "phrase").unwrap();
        v.delete("b/passphrase").unwrap();
        let raw = std::fs::read(v.path()).unwrap();
        assert!(!raw.windows(6).any(|w| w == b"s3cret"));

        v.lock();
        assert!(matches!(v.get("a/password"), Err(StoreError::Locked)));
        assert!(matches!(v.set("x", "y"), Err(StoreError::Locked)));
        assert!(matches!(
            v.unlock("nope-nope"),
            Err(VaultError::WrongPassword)
        ));

        // A fresh instance (next app start) reads the same secrets.
        let again = vault(dir.path());
        again.unlock("master-pass").unwrap();
        assert_eq!(again.get("a/password").unwrap().unwrap().as_str(), "s3cret");
        assert_eq!(again.get("b/passphrase").unwrap(), None);
        assert_eq!(again.entry_count(), Some(1));

        again.change_password("master-pass", "new-master").unwrap();
        let third = vault(dir.path());
        assert!(matches!(
            third.unlock("master-pass"),
            Err(VaultError::WrongPassword)
        ));
        third.unlock("new-master").unwrap();
        assert_eq!(third.get("a/password").unwrap().unwrap().as_str(), "s3cret");
        third.verify("new-master").unwrap();

        assert!(matches!(
            third.destroy("wrong-one"),
            Err(VaultError::WrongPassword)
        ));
        third.destroy("new-master").unwrap();
        assert!(!third.exists() && !third.is_unlocked());
    }

    #[test]
    fn damaged_file_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let v = vault(dir.path());
        std::fs::write(v.path(), b"not a vault at all, just text").unwrap();
        assert!(matches!(v.unlock("whatever1"), Err(VaultError::Corrupt(_))));
    }
}
