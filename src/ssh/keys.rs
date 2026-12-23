//! Creating SSH key pairs and installing a public key on a server (what
//! `ssh-keygen` and `ssh-copy-id` do).

use crate::sftp::remote_join;
use crate::terminal::session::Sftp;
use anyhow::{anyhow, bail, Context as _, Result};
use ring::rand::{SecureRandom, SystemRandom};
use russh::keys::ssh_key::{private::Ed25519Keypair, Cipher, Kdf, LineEnding};
use russh::keys::PrivateKey;
use russh_sftp::protocol::OpenFlags;
use std::io::Write;
use std::path::{Path, PathBuf};
use tokio::io::AsyncWriteExt;
use zeroize::Zeroizing;

/// bcrypt rounds for a key's passphrase (`ssh-keygen` uses 16 or 24).
const ROUNDS: u32 = 24;
/// Larger than any real `authorized_keys`.
const MAX_AUTHORIZED: u64 = 1024 * 1024;

/// A key pair on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalKey {
    /// The private key file.
    pub path: PathBuf,
    /// The line of the `.pub` file.
    pub public: String,
}

pub fn ssh_dir() -> Option<PathBuf> {
    Some(directories::BaseDirs::new()?.home_dir().join(".ssh"))
}

fn public_path(path: &Path) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(".pub");
    p.into()
}

/// Key pairs in `dir`: private keys that have their `.pub` file.
pub fn local_keys(dir: &Path) -> Vec<LocalKey> {
    let mut out: Vec<LocalKey> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let public_file = e.path();
            if public_file.extension()? != "pub" {
                return None;
            }
            let path = public_file.with_extension("");
            if !path.is_file() {
                return None;
            }
            let public = std::fs::read_to_string(&public_file).ok()?;
            let public = check_public(&public).ok()?;
            Some(LocalKey { path, public })
        })
        .collect();
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// A public key as one clean line.
fn check_public(text: &str) -> Result<String> {
    let line = text.trim();
    if line.lines().count() != 1 {
        bail!("the public key must be a single line");
    }
    russh::keys::ssh_key::PublicKey::from_openssh(line).context("this is not a public key")?;
    Ok(line.to_string())
}

fn random<const N: usize>() -> Result<Zeroizing<[u8; N]>> {
    let mut b = Zeroizing::new([0u8; N]);
    SystemRandom::new()
        .fill(&mut *b)
        .map_err(|_| anyhow!("the system gave no random numbers"))?;
    Ok(b)
}

/// Creates an Ed25519 key pair at `path` and `path.pub`. Never replaces a
/// file. An empty passphrase leaves the private key unencrypted.
pub fn create(path: &Path, comment: &str, passphrase: &str) -> Result<LocalKey> {
    let comment = comment.trim();
    if comment.chars().any(char::is_control) {
        bail!("the comment must be a single line");
    }
    let public_file = public_path(path);
    for p in [path, public_file.as_path()] {
        if p.exists() {
            bail!("{} already exists; choose another name", p.display());
        }
    }
    let seed = random::<32>()?;
    let mut key = PrivateKey::from(Ed25519Keypair::from_seed(&seed));
    key.set_comment(comment);
    let public = key.public_key().to_openssh()?;
    if !passphrase.is_empty() {
        let kdf = Kdf::Bcrypt {
            salt: random::<16>()?.to_vec(),
            rounds: ROUNDS,
        };
        let check = u32::from_ne_bytes(*random::<4>()?);
        key = key.encrypt_with(Cipher::Aes256Ctr, kdf, check, passphrase)?;
    }
    let private = key.to_openssh(LineEnding::LF)?;

    if let Some(dir) = path.parent().filter(|d| !d.is_dir()) {
        create_private_dir(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    write_new(path, private.as_bytes(), 0o600)?;
    if let Err(e) = write_new(&public_file, format!("{public}\n").as_bytes(), 0o644) {
        // Half a pair is of no use, and this file was just made here.
        let _ = std::fs::remove_file(path);
        return Err(e);
    }
    Ok(LocalKey {
        path: path.to_path_buf(),
        public,
    })
}

fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir)
}

fn write_new(path: &Path, data: &[u8], _mode: u32) -> Result<()> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, _mode);
    let mut f = o
        .open(path)
        .with_context(|| format!("cannot create {}", path.display()))?;
    f.write_all(data)
        .and_then(|()| f.sync_all())
        .with_context(|| format!("cannot write {}", path.display()))
}

/// The key's data in an `authorized_keys` line or public key.
fn has_key(line: &str, data: &str) -> bool {
    !line.trim_start().starts_with('#') && line.split_whitespace().any(|w| w == data)
}

/// Size of a file or folder, `None` if it does not exist. Any other failure
/// is an error: a file that cannot be looked at must not seem to be missing.
async fn size_of(sftp: &Sftp, path: &str) -> Result<Option<u64>> {
    use russh_sftp::{client::error::Error, protocol::StatusCode};
    match sftp.metadata(path).await {
        Ok(m) => Ok(Some(m.size.unwrap_or(0))),
        Err(Error::Status(s)) if s.status_code == StatusCode::NoSuchFile => Ok(None),
        Err(e) => Err(anyhow!("cannot look at {path}: {e}")),
    }
}

/// What [`install`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    /// `false`: the server had the key already.
    pub added: bool,
    /// Something others may write to, which makes sshd ignore the keys.
    pub loose: Option<String>,
}

/// Adds a public key to `~/.ssh/authorized_keys` on the server. Existing
/// lines are never touched: the key is appended.
pub async fn install(sftp: &Sftp, public: &str) -> Result<Installed> {
    let public = check_public(public)?;
    let data = public
        .split_whitespace()
        .nth(1)
        .ok_or_else(|| anyhow!("this is not a public key"))?;
    let home = sftp
        .canonicalize(".")
        .await
        .map_err(|e| anyhow!("cannot find the home folder: {e}"))?
        .to_string();
    let dir = remote_join(&home, ".ssh");
    let file = remote_join(&dir, "authorized_keys");
    if size_of(sftp, &dir).await?.is_none() {
        crate::sftp::sftp_mkdir(sftp, &dir).await?;
        crate::sftp::sftp_chmod(sftp, &dir, 0o700).await?;
    }
    let old = match size_of(sftp, &file).await? {
        Some(n) if n > MAX_AUTHORIZED => bail!("{file} is unexpectedly large"),
        Some(_) => Some(
            sftp.read(&file)
                .await
                .map_err(|e| anyhow!("cannot read {file}: {e}"))?,
        ),
        None => None,
    };
    let text = String::from_utf8_lossy(old.as_deref().unwrap_or_default()).into_owned();
    let added = !text.lines().any(|l| has_key(l, data));
    if added {
        let gap = if text.is_empty() || text.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        let flags = OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::APPEND;
        let mut f = sftp
            .open_with_flags(&file, flags)
            .await
            .map_err(|e| anyhow!("cannot write {file}: {e}"))?;
        // Servers that ignore APPEND write where they are told.
        use tokio::io::AsyncSeekExt;
        let end = old.as_ref().map_or(0, |o| o.len() as u64);
        f.seek(std::io::SeekFrom::Start(end)).await?;
        f.write_all(format!("{gap}{public}\n").as_bytes())
            .await
            .with_context(|| format!("cannot write {file}"))?;
        f.shutdown()
            .await
            .with_context(|| format!("cannot write {file}"))?;
        if old.is_none() {
            crate::sftp::sftp_chmod(sftp, &file, 0o600).await?;
        }
        let now = sftp
            .read(&file)
            .await
            .map_err(|e| anyhow!("cannot check {file}: {e}"))?;
        if !String::from_utf8_lossy(&now)
            .lines()
            .any(|l| has_key(l, data))
        {
            bail!("the server did not keep the key in {file}");
        }
    }
    let mut loose = None;
    for p in [&home, &dir, &file] {
        let mode = sftp.metadata(p).await.ok().and_then(|m| m.permissions);
        if mode.is_some_and(|m| m & 0o022 != 0) {
            loose = Some(p.clone());
        }
    }
    Ok(Installed { added, loose })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_pair_can_be_loaded_and_is_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("id_test");
        let made = create(&path, "me@here", "").unwrap();
        assert!(made.public.starts_with("ssh-ed25519 "));
        assert!(made.public.ends_with(" me@here"));
        let key = russh::keys::load_secret_key(&path, None).unwrap();
        assert_eq!(key.public_key().to_openssh().unwrap(), made.public);
        assert_eq!(local_keys(path.parent().unwrap()), [made]);
        let before = std::fs::read(&path).unwrap();
        assert!(create(&path, "", "").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn a_passphrase_protects_the_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("id_test");
        let made = create(&path, "", "correct horse").unwrap();
        assert!(matches!(
            russh::keys::load_secret_key(&path, None),
            Err(russh::keys::Error::KeyIsEncrypted)
        ));
        assert!(russh::keys::load_secret_key(&path, Some("wrong")).is_err());
        let key = russh::keys::load_secret_key(&path, Some("correct horse")).unwrap();
        let data = |s: &str| s.split_whitespace().nth(1).map(str::to_string);
        assert_eq!(
            data(&key.public_key().to_openssh().unwrap()),
            data(&made.public)
        );
    }

    #[test]
    fn two_keys_differ() {
        let dir = tempfile::tempdir().unwrap();
        let a = create(&dir.path().join("a"), "", "").unwrap();
        let b = create(&dir.path().join("b"), "", "").unwrap();
        assert_ne!(a.public, b.public);
    }

    #[test]
    fn only_a_whole_key_counts_as_present() {
        assert!(has_key("ssh-ed25519 AAAA me", "AAAA"));
        assert!(has_key("from=\"10.*\" ssh-ed25519 AAAA", "AAAA"));
        assert!(!has_key("# ssh-ed25519 AAAA", "AAAA"));
        assert!(!has_key("ssh-ed25519 AAAAB", "AAAA"));
        assert!(check_public("ssh-ed25519 AAAA\nother").is_err());
    }
}
