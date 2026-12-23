//! Host-key verification against `known_hosts` files (OpenSSH format).
//!
//! RustermX keeps its own file (`<config>/known_hosts`) which it is the only
//! writer of. The user's `~/.ssh/known_hosts` is also consulted, read-only, so
//! hosts already trusted with OpenSSH are not asked about again.
//!
//! A key that differs from a recorded key of the same algorithm is reported
//! as [`HostKeyStatus::Changed`]; callers must refuse the connection.

use russh::keys::{self, Algorithm, HashAlg, PublicKey};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyStatus {
    /// The key is recorded for this host.
    Trusted,
    /// No key of this algorithm is recorded for this host. `other`: keys of
    /// another algorithm are (or an entry could not be read), so it is not
    /// simply a new host.
    Unknown { other: bool },
    /// A *different* key of the same algorithm is recorded: possible
    /// man-in-the-middle attack.
    Changed { file: PathBuf, line: usize },
}

#[derive(Debug, Clone)]
pub struct KnownHosts {
    own: PathBuf,
    read_only: Vec<PathBuf>,
}

impl KnownHosts {
    /// `own` is written to when the user trusts a key; `read_only` files are
    /// only consulted.
    pub fn new(own: PathBuf, read_only: Vec<PathBuf>) -> Self {
        Self { own, read_only }
    }

    /// RustermX's file plus the user's OpenSSH file, if there is a home dir.
    pub fn with_user_file(own: PathBuf) -> Self {
        let user = directories::BaseDirs::new()
            .map(|d| d.home_dir().join(".ssh").join("known_hosts"))
            .into_iter()
            .collect();
        Self::new(own, user)
    }

    pub fn own_file(&self) -> &Path {
        &self.own
    }

    pub fn check(&self, host: &str, port: u16, key: &PublicKey) -> HostKeyStatus {
        let mut trusted = false;
        let mut other = false;
        for file in std::iter::once(&self.own).chain(&self.read_only) {
            match keys::check_known_hosts_path(host, port, key, file) {
                Ok(true) => trusted = true,
                Ok(false) => {
                    other |= keys::known_hosts::known_host_keys_path(host, port, file)
                        .is_ok_and(|k| !k.is_empty());
                }
                Err(keys::Error::KeyChanged { line }) => {
                    return HostKeyStatus::Changed {
                        file: file.clone(),
                        line,
                    }
                }
                // An unreadable or partly unparsable file must not block the
                // connection outright; the host is then treated as unknown
                // and the user is asked.
                Err(e) => {
                    tracing::warn!("ignoring {}: {e}", file.display());
                    other = true;
                }
            }
        }
        if trusted {
            HostKeyStatus::Trusted
        } else {
            HostKeyStatus::Unknown { other }
        }
    }

    /// Algorithms of the keys recorded for `host:port`. Asking the server
    /// for these first makes a changed key show as changed.
    pub fn algorithms(&self, host: &str, port: u16) -> Vec<Algorithm> {
        std::iter::once(&self.own)
            .chain(&self.read_only)
            .filter_map(|f| keys::known_hosts::known_host_keys_path(host, port, f).ok())
            .flatten()
            .map(|(_, key)| key.algorithm())
            .collect()
    }

    /// Records `key` for `host:port` in RustermX's own file.
    pub fn trust(&self, host: &str, port: u16, key: &PublicKey) -> anyhow::Result<()> {
        keys::known_hosts::learn_known_hosts_path(host, port, key, &self.own)?;
        Ok(())
    }

    /// Removes every entry for `host:port` from RustermX's own file. Returns
    /// the number of lines removed. The user's OpenSSH file is never edited.
    pub fn forget(&self, host: &str, port: u16) -> anyhow::Result<usize> {
        let Some(text) = crate::utils::fs::read_optional(&self.own)? else {
            return Ok(0);
        };
        let pattern = host_pattern(host, port);
        let mut removed = 0;
        let mut out = String::with_capacity(text.len());
        for line in text.lines() {
            let hosts = line.split_whitespace().next().unwrap_or("");
            if !line.starts_with('#') && hosts.split(',').any(|h| h == pattern) {
                removed += 1;
                continue;
            }
            out.push_str(line);
            out.push('\n');
        }
        if removed > 0 {
            crate::utils::fs::write_atomic(&self.own, out.as_bytes())?;
        }
        Ok(removed)
    }
}

/// `host` for port 22, `[host]:port` otherwise (OpenSSH convention).
pub fn host_pattern(host: &str, port: u16) -> String {
    if port == 22 {
        host.to_string()
    } else {
        format!("[{host}]:{port}")
    }
}

/// `SHA256:…` fingerprint, as printed by `ssh-keygen -l`.
pub fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const K1: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJA/BAq87Psx2LKCcz9kSDfwy9EfDkjxCM21bDh96K6a";
    const K2: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJ62zU+ZF1k5vNvsb1tARU/nyujsYWjLsEPnH6yy6VuW";

    fn key(s: &str) -> PublicKey {
        PublicKey::from_openssh(s).unwrap()
    }

    #[test]
    fn trust_check_change_forget() {
        let dir = tempfile::tempdir().unwrap();
        let kh = KnownHosts::new(dir.path().join("known_hosts"), vec![]);
        let (k1, k2) = (key(K1), key(K2));

        assert_eq!(
            kh.check("srv", 2222, &k1),
            HostKeyStatus::Unknown { other: false }
        );
        kh.trust("srv", 2222, &k1).unwrap();
        assert_eq!(kh.check("srv", 2222, &k1), HostKeyStatus::Trusted);
        // Same host on another port is a different entry.
        assert_eq!(
            kh.check("srv", 22, &k1),
            HostKeyStatus::Unknown { other: false }
        );
        assert!(matches!(
            kh.check("srv", 2222, &k2),
            HostKeyStatus::Changed { .. }
        ));

        assert_eq!(kh.forget("srv", 2222).unwrap(), 1);
        assert_eq!(
            kh.check("srv", 2222, &k2),
            HostKeyStatus::Unknown { other: false }
        );
    }

    #[test]
    fn read_only_file_is_consulted_but_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path().join("user_known_hosts");
        std::fs::write(&user, format!("# comment\nsrv {K1}\n")).unwrap();
        let kh = KnownHosts::new(dir.path().join("own"), vec![user.clone()]);
        assert_eq!(kh.check("srv", 22, &key(K1)), HostKeyStatus::Trusted);
        assert!(matches!(
            kh.check("srv", 22, &key(K2)),
            HostKeyStatus::Changed { file, .. } if file == user
        ));
        assert_eq!(kh.forget("srv", 22).unwrap(), 0);
        assert!(std::fs::read_to_string(&user).unwrap().contains("srv "));
    }

    #[test]
    fn a_key_of_another_kind_is_not_a_new_host() {
        const EC: &str = "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBHpa6+qwAgy+mMqjfxeZJ/QONksLvjnC1qYgLOxJRkBl6BigKEA6CGfkwO5W7ScH3i+cD69pFhkETndtVbQfws8=";
        let dir = tempfile::tempdir().unwrap();
        let own = dir.path().join("own");
        std::fs::write(&own, format!("srv {EC}\n")).unwrap();
        let kh = KnownHosts::new(own, vec![]);
        assert_eq!(
            kh.check("srv", 22, &key(K1)),
            HostKeyStatus::Unknown { other: true }
        );
        assert_eq!(
            kh.check("new", 22, &key(K1)),
            HostKeyStatus::Unknown { other: false }
        );
        kh.trust("two", 22, &key(K1)).unwrap();
        assert_eq!(kh.algorithms("two", 22), [Algorithm::Ed25519]);
    }

    #[test]
    fn fingerprint_format() {
        assert!(fingerprint(&key(K1)).starts_with("SHA256:"));
        assert_eq!(host_pattern("h", 22), "h");
        assert_eq!(host_pattern("h", 2200), "[h]:2200");
    }
}
