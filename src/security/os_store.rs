//! The OS credential store through `keyring-core`: Windows Credential
//! Manager on Windows, the Secret Service (GNOME Keyring, KWallet) on Linux.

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
        #[cfg(not(any(windows, target_os = "linux")))]
        return Err("no supported OS credential store on this platform".into());
        #[cfg(any(windows, target_os = "linux"))]
        Ok(Self { store })
    }

    fn entry(&self, account: &str) -> Result<Entry, StoreError> {
        Entry::new_in_store(&self.store, SERVICE, account).map_err(|e| fail(&e))
    }
}

impl SecretBackend for OsKeyring {
    fn name(&self) -> &'static str {
        if cfg!(windows) {
            "Windows Credential Manager"
        } else {
            "the system keyring"
        }
    }

    fn get(&self, account: &str) -> Result<Option<Zeroizing<String>>, StoreError> {
        match self.entry(account)?.get_password() {
            Ok(p) => Ok(Some(Zeroizing::new(p))),
            Err(Error::NoEntry) => Ok(None),
            Err(e) => Err(fail(&e)),
        }
    }

    fn set(&self, account: &str, secret: &str) -> Result<(), StoreError> {
        self.entry(account)?
            .set_password(secret)
            .map_err(|e| fail(&e))
    }

    fn delete(&self, account: &str) -> Result<(), StoreError> {
        match self.entry(account)?.delete_credential() {
            Ok(()) | Err(Error::NoEntry) => Ok(()),
            Err(e) => Err(fail(&e)),
        }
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
