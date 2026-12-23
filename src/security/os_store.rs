//! The OS credential store through `keyring-core`: Windows Credential
//! Manager on Windows, the Secret Service (GNOME Keyring, KWallet) on Linux,
//! the Keychain on macOS.

use super::{SecretBackend, StoreError, SERVICE};
use keyring_core::{CredentialStore, Entry, Error};
use std::sync::Arc;
use zeroize::Zeroizing;

pub struct OsKeyring {
    store: Arc<CredentialStore>,
}

impl OsKeyring {
    /// Connects to the platform store. Fails on Linux when no Secret Service
    /// is running (headless servers, minimal desktops).
    pub fn open() -> Result<Self, String> {
        #[cfg(windows)]
        let store: Arc<CredentialStore> =
            windows_native_keyring_store::Store::new().map_err(|e| describe(&e))?;
        #[cfg(target_os = "linux")]
        let store: Arc<CredentialStore> =
            zbus_secret_service_keyring_store::Store::new().map_err(|e| {
                format!(
                    "no Secret Service is running ({}); install or start GNOME Keyring or \
                     KWallet, or use the master-password vault",
                    describe(&e)
                )
            })?;
        #[cfg(target_os = "macos")]
        let store: Arc<CredentialStore> =
            apple_native_keyring_store::keychain::Store::new().map_err(|e| describe(&e))?;
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        return Err("no supported OS credential store on this platform".into());
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        Ok(Self { store })
    }

    fn entry(&self, service: &str, account: &str) -> Result<Entry, StoreError> {
        Entry::new_in_store(&self.store, service, account).map_err(|e| fail(&e))
    }

    /// Saves as the application did under its old name (tests).
    #[doc(hidden)]
    pub fn set_old(&self, account: &str, secret: &str) -> Result<(), StoreError> {
        self.entry(crate::OLD_NAME, account)?
            .set_password(secret)
            .map_err(|e| fail(&e))
    }

    #[doc(hidden)]
    pub fn has_old(&self, account: &str) -> Result<bool, StoreError> {
        Ok(self.read(crate::OLD_NAME, account)?.is_some())
    }

    fn read(&self, service: &str, account: &str) -> Result<Option<Zeroizing<String>>, StoreError> {
        match self.entry(service, account)?.get_password() {
            Ok(p) => Ok(Some(Zeroizing::new(p))),
            Err(Error::NoEntry) => Ok(None),
            Err(e) => Err(fail(&e)),
        }
    }

    fn remove(&self, service: &str, account: &str) -> Result<(), StoreError> {
        match self.entry(service, account)?.delete_credential() {
            Ok(()) | Err(Error::NoEntry) => Ok(()),
            Err(e) => Err(fail(&e)),
        }
    }
}

impl SecretBackend for OsKeyring {
    fn name(&self) -> &'static str {
        if cfg!(windows) {
            "Windows Credential Manager"
        } else if cfg!(target_os = "macos") {
            "the macOS Keychain"
        } else {
            "the system keyring"
        }
    }

    fn get(&self, account: &str) -> Result<Option<Zeroizing<String>>, StoreError> {
        if let Some(p) = self.read(SERVICE, account)? {
            return Ok(Some(p));
        }
        // Saved under the application's old name: found there, and moved.
        let old = self.read(crate::OLD_NAME, account)?;
        if let Some(p) = &old {
            if let Err(e) = self.set(account, p) {
                tracing::warn!("a saved secret keeps its old name: {e}");
            }
        }
        Ok(old)
    }

    fn set(&self, account: &str, secret: &str) -> Result<(), StoreError> {
        self.entry(SERVICE, account)?
            .set_password(secret)
            .map_err(|e| fail(&e))?;
        // Only one copy, so that forgetting it later forgets it everywhere.
        self.remove(crate::OLD_NAME, account)
    }

    fn delete(&self, account: &str) -> Result<(), StoreError> {
        let old = self.remove(crate::OLD_NAME, account);
        self.remove(SERVICE, account).and(old)
    }
}

fn fail(e: &Error) -> StoreError {
    match e {
        Error::NoStorageAccess(_) => StoreError::Locked,
        other => StoreError::Failed(describe(other)),
    }
}

/// Error text that never includes secret bytes (some variants carry the
/// stored data).
fn describe(e: &Error) -> String {
    match e {
        Error::BadEncoding(_) => "a stored secret is not valid text".into(),
        Error::BadDataFormat(_, _) => "a stored secret has an unexpected format".into(),
        Error::Ambiguous(_) => "several stored entries match".into(),
        other => other.to_string(),
    }
}
