//! Password-based encryption for the master-password vault and encrypted
//! exports.
//!
//! The key is derived with **Argon2id** and the data sealed with
//! **ChaCha20-Poly1305** (from `ring`, already used by the SSH and TLS
//! stacks). The file layout is
//!
//! ```text
//! magic[8] | version u8 | m_cost u32 | t_cost u32 | p_cost u8 | salt[16] | nonce[12] | ciphertext+tag
//! ```
//!
//! Integers are little-endian. Everything before the ciphertext is the
//! AEAD's associated data, so a modified header (weaker parameters, another
//! salt) makes decryption fail instead of being trusted.

use argon2::{Algorithm, Argon2, Params, Version};
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305, NONCE_LEN};
use ring::rand::{SecureRandom, SystemRandom};
use zeroize::Zeroizing;

const VERSION: u8 = 1;
const SALT_LEN: usize = 16;
const KEY_LEN: usize = 32;
const TAG_LEN: usize = 16;
const HEADER_LEN: usize = 8 + 1 + 4 + 4 + 1 + SALT_LEN + NONCE_LEN;

/// Argon2id cost. The default follows the OWASP recommendation for
/// Argon2id (19 MiB, 2 passes): strong, yet light on memory, which matters
/// for an app that aims to stay small.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KdfParams {
    pub m_cost_kib: u32,
    pub t_cost: u32,
    pub p_cost: u8,
}

impl Default for KdfParams {
    fn default() -> Self {
        Self {
            m_cost_kib: 19 * 1024,
            t_cost: 2,
            p_cost: 1,
        }
    }
}

impl KdfParams {
    /// Cheap parameters for unit tests only.
    #[doc(hidden)]
    pub const TEST: KdfParams = KdfParams {
        m_cost_kib: 64,
        t_cost: 1,
        p_cost: 1,
    };

    /// Upper bounds accepted when reading a file, so a crafted header cannot
    /// make RustermX allocate gigabytes or spin for minutes.
    fn within_limits(&self) -> bool {
        self.m_cost_kib <= 1024 * 1024 && self.t_cost <= 64 && self.p_cost <= 16
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CryptoError {
    #[error("the file is not in the expected format")]
    NotOurs,
    #[error("the file was written by a newer RustermX")]
    Newer,
    #[error("wrong password, or the file is damaged")]
    WrongPassword,
    #[error("encryption failed: {0}")]
    Internal(&'static str),
}

/// Salt and cost of a derived key; written in the header of every file it
/// seals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyInfo {
    pub params: KdfParams,
    pub salt: [u8; SALT_LEN],
}

/// A key derived from a password. The password itself is not kept.
pub struct DerivedKey {
    pub info: KeyInfo,
    key: Zeroizing<[u8; KEY_LEN]>,
}

impl std::fmt::Debug for DerivedKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DerivedKey")
            .field("info", &self.info)
            .finish_non_exhaustive()
    }
}

fn random<const N: usize>() -> Result<[u8; N], CryptoError> {
    let mut b = [0u8; N];
    SystemRandom::new()
        .fill(&mut b)
        .map_err(|_| CryptoError::Internal("no system random source"))?;
    Ok(b)
}

impl DerivedKey {
    /// Derives a key with a fresh random salt.
    pub fn new(password: &str, params: KdfParams) -> Result<Self, CryptoError> {
        let info = KeyInfo {
            params,
            salt: random()?,
        };
        Self::derive(password, info)
    }

    /// Derives the key described by `info` (to open an existing file).
    pub fn derive(password: &str, info: KeyInfo) -> Result<Self, CryptoError> {
        let p = info.params;
        let params = Params::new(p.m_cost_kib, p.t_cost, p.p_cost as u32, Some(KEY_LEN))
            .map_err(|_| CryptoError::NotOurs)?;
        let mut key = Zeroizing::new([0u8; KEY_LEN]);
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password_into(password.as_bytes(), &info.salt, &mut *key)
            .map_err(|_| CryptoError::Internal("key derivation failed"))?;
        Ok(Self { info, key })
    }

    /// Encrypts `plaintext` into a complete file (header included).
    pub fn seal(&self, magic: &[u8; 8], plaintext: &[u8]) -> Result<Vec<u8>, CryptoError> {
        let nonce: [u8; NONCE_LEN] = random()?;
        let mut out = Vec::with_capacity(HEADER_LEN + plaintext.len() + TAG_LEN);
        out.extend_from_slice(magic);
        out.push(VERSION);
        out.extend_from_slice(&self.info.params.m_cost_kib.to_le_bytes());
        out.extend_from_slice(&self.info.params.t_cost.to_le_bytes());
        out.push(self.info.params.p_cost);
        out.extend_from_slice(&self.info.salt);
        out.extend_from_slice(&nonce);
        let header = out.clone();
        // Room for the tag up front: no reallocation leaves a plaintext copy
        // behind in freed memory.
        let mut body = Vec::with_capacity(plaintext.len() + TAG_LEN);
        body.extend_from_slice(plaintext);
        self.aead()?
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(&header[..]),
                &mut body,
            )
            .map_err(|_| CryptoError::Internal("seal failed"))?;
        // Sealing happened in place, so `body` now holds only ciphertext.
        out.extend_from_slice(&body);
        Ok(out)
    }

    /// Decrypts a file sealed with this key (same salt and parameters).
    pub fn open(&self, magic: &[u8; 8], data: &[u8]) -> Result<Zeroizing<Vec<u8>>, CryptoError> {
        let header = parse_header(magic, data)?;
        if header.info != self.info {
            return Err(CryptoError::WrongPassword);
        }
        let mut body = Zeroizing::new(data[HEADER_LEN..].to_vec());
        let len = self
            .aead()?
            .open_in_place(
                Nonce::assume_unique_for_key(header.nonce),
                Aad::from(&data[..HEADER_LEN]),
                &mut body,
            )
            .map_err(|_| CryptoError::WrongPassword)?
            .len();
        body.truncate(len);
        Ok(body)
    }

    fn aead(&self) -> Result<LessSafeKey, CryptoError> {
        UnboundKey::new(&CHACHA20_POLY1305, &*self.key)
            .map(LessSafeKey::new)
            .map_err(|_| CryptoError::Internal("bad key"))
    }
}

struct Header {
    info: KeyInfo,
    nonce: [u8; NONCE_LEN],
}

fn parse_header(magic: &[u8; 8], data: &[u8]) -> Result<Header, CryptoError> {
    if data.len() < HEADER_LEN + TAG_LEN || &data[..8] != magic {
        return Err(CryptoError::NotOurs);
    }
    match data[8] {
        VERSION => {}
        v if v > VERSION => return Err(CryptoError::Newer),
        _ => return Err(CryptoError::NotOurs),
    }
    let u32_at = |i: usize| u32::from_le_bytes(data[i..i + 4].try_into().expect("4 bytes"));
    let params = KdfParams {
        m_cost_kib: u32_at(9),
        t_cost: u32_at(13),
        p_cost: data[17],
    };
    if !params.within_limits() {
        return Err(CryptoError::NotOurs);
    }
    let mut salt = [0u8; SALT_LEN];
    salt.copy_from_slice(&data[18..18 + SALT_LEN]);
    let mut nonce = [0u8; NONCE_LEN];
    nonce.copy_from_slice(&data[18 + SALT_LEN..HEADER_LEN]);
    Ok(Header {
        info: KeyInfo { params, salt },
        nonce,
    })
}

/// Does `data` start with this file type's magic?
pub fn has_magic(magic: &[u8; 8], data: &[u8]) -> bool {
    data.len() >= 8 && &data[..8] == magic
}

/// Reads the header of a sealed file, derives the key from `password` and
/// decrypts. Returns the key too, so the caller can re-seal later without
/// keeping the password.
pub fn open_with_password(
    magic: &[u8; 8],
    password: &str,
    data: &[u8],
) -> Result<(DerivedKey, Zeroizing<Vec<u8>>), CryptoError> {
    let header = parse_header(magic, data)?;
    let key = DerivedKey::derive(password, header.info)?;
    let plain = key.open(magic, data)?;
    Ok((key, plain))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAGIC: &[u8; 8] = b"NXTEST01";

    #[test]
    fn round_trip_and_wrong_password() {
        let key = DerivedKey::new("correct horse", KdfParams::TEST).unwrap();
        let sealed = key.seal(MAGIC, b"top secret").unwrap();
        assert!(!sealed.windows(10).any(|w| w == b"top secret"));
        let (_, plain) = open_with_password(MAGIC, "correct horse", &sealed).unwrap();
        assert_eq!(&plain[..], b"top secret");
        assert_eq!(
            open_with_password(MAGIC, "wrong", &sealed).unwrap_err(),
            CryptoError::WrongPassword
        );
    }

    #[test]
    fn tampering_is_detected() {
        let key = DerivedKey::new("pw", KdfParams::TEST).unwrap();
        let sealed = key.seal(MAGIC, b"data").unwrap();
        // Flip a ciphertext bit.
        let mut c = sealed.clone();
        let last = c.len() - 1;
        c[last] ^= 1;
        assert_eq!(key.open(MAGIC, &c).unwrap_err(), CryptoError::WrongPassword);
        // Lower the cost in the header: the key no longer matches.
        let mut h = sealed.clone();
        h[13] = 2;
        assert!(open_with_password(MAGIC, "pw", &h).is_err());
        // Other file type, truncated file, absurd parameters.
        assert_eq!(
            open_with_password(b"NXOTHER1", "pw", &sealed).unwrap_err(),
            CryptoError::NotOurs
        );
        assert_eq!(
            open_with_password(MAGIC, "pw", &sealed[..20]).unwrap_err(),
            CryptoError::NotOurs
        );
        let mut big = sealed.clone();
        big[9..13].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(
            open_with_password(MAGIC, "pw", &big).unwrap_err(),
            CryptoError::NotOurs
        );
        let mut newer = sealed;
        newer[8] = 9;
        assert_eq!(
            open_with_password(MAGIC, "pw", &newer).unwrap_err(),
            CryptoError::Newer
        );
    }

    #[test]
    fn every_seal_uses_a_fresh_nonce() {
        let key = DerivedKey::new("pw", KdfParams::TEST).unwrap();
        let a = key.seal(MAGIC, b"same").unwrap();
        let b = key.seal(MAGIC, b"same").unwrap();
        assert_ne!(a, b);
        assert_eq!(&key.open(MAGIC, &b).unwrap()[..], b"same");
    }
}
