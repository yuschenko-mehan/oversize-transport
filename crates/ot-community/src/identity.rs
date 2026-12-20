//! Ключ користувача (Ed25519): підпис позначок, голосів і профілю рації.
//!
//! Автор позначки — це відкритий ключ, а не ім'я чи телефон. Показуємо короткий відбиток.
//! Ключ можна змінити (наприклад, на кожну поїздку), щоб позначки різних поїздок не пов'язувалися,
//! але тоді накопичена довіра до старого ключа не переходить.

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use ot_core::{Error, Result};
use sha2::{Digest, Sha256};
use std::path::Path;

/// Відкритий ключ автора, 64 шістнадцяткові символи.
pub type AuthorId = String;

pub struct Identity {
    key: SigningKey,
}

impl Identity {
    /// Новий випадковий ключ.
    pub fn generate() -> Result<Self> {
        let mut b = [0u8; 32];
        fill_random(&mut b)?;
        Ok(Self::from_secret_bytes(b))
    }

    pub fn from_secret_bytes(b: [u8; 32]) -> Self {
        Self {
            key: SigningKey::from_bytes(&b),
        }
    }

    pub fn from_secret_hex(s: &str) -> Result<Self> {
        let v = from_hex(s.trim())?;
        let b: [u8; 32] = v
            .try_into()
            .map_err(|_| Error::invalid("секретний ключ має бути 32 байти (64 hex-символи)"))?;
        Ok(Self::from_secret_bytes(b))
    }

    pub fn secret_hex(&self) -> String {
        to_hex(&self.key.to_bytes())
    }

    /// Відкритий ключ (ідентифікатор автора).
    pub fn author(&self) -> AuthorId {
        to_hex(&self.key.verifying_key().to_bytes())
    }

    pub fn sign(&self, msg: &[u8]) -> String {
        to_hex(&self.key.sign(msg).to_bytes())
    }

    /// Читає ключ із файлу або створює новий (права 0600 на Unix). Повертає (ключ, чи створено).
    pub fn load_or_create(path: &Path) -> Result<(Self, bool)> {
        if path.exists() {
            let s = std::fs::read_to_string(path)?;
            return Ok((Self::from_secret_hex(&s)?, false));
        }
        let id = Self::generate()?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        write_private(path, id.secret_hex().as_bytes())?;
        Ok((id, true))
    }
}

#[cfg(unix)]
fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(data)?;
    Ok(())
}

#[cfg(not(unix))]
fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    std::fs::write(path, data)?;
    Ok(())
}

/// Чи справжній підпис `sig_hex` автора `author_hex` під повідомленням.
pub fn verify(author_hex: &str, msg: &[u8], sig_hex: &str) -> bool {
    let (Ok(pk), Ok(sig)) = (from_hex(author_hex), from_hex(sig_hex)) else {
        return false;
    };
    let (Ok(pk), Ok(sig)) = (<[u8; 32]>::try_from(pk), <[u8; 64]>::try_from(sig)) else {
        return false;
    };
    let Ok(vk) = VerifyingKey::from_bytes(&pk) else {
        return false;
    };
    vk.verify_strict(msg, &Signature::from_bytes(&sig)).is_ok()
}

/// Короткий відбиток ключа для людей: «ab12-cd34-ef56».
pub fn fingerprint(author_hex: &str) -> String {
    let h = Sha256::digest(author_hex.as_bytes());
    let s = to_hex(&h[..6]);
    format!("{}-{}-{}", &s[0..4], &s[4..8], &s[8..12])
}

/// Ідентифікатор вмісту: перші 128 біт SHA-256.
pub fn content_id(bytes: &[u8]) -> String {
    to_hex(&Sha256::digest(bytes)[..16])
}

pub fn fill_random(buf: &mut [u8]) -> Result<()> {
    getrandom::fill(buf).map_err(|e| Error::Unavailable(format!("немає джерела випадковості: {e}")))
}

/// Випадкове число (для затримки відправлення). Без джерела випадковості — 0.
pub fn random_u64() -> u64 {
    let mut b = [0u8; 8];
    match fill_random(&mut b) {
        Ok(()) => u64::from_le_bytes(b),
        Err(_) => 0,
    }
}

pub fn to_hex(b: &[u8]) -> String {
    const H: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(b.len() * 2);
    for x in b {
        s.push(H[(x >> 4) as usize] as char);
        s.push(H[(x & 15) as usize] as char);
    }
    s
}

pub fn from_hex(s: &str) -> Result<Vec<u8>> {
    if !s.len().is_multiple_of(2) || !s.is_ascii() {
        return Err(Error::invalid("неправильний hex-рядок"));
    }
    (0..s.len())
        .step_by(2)
        .map(|i| {
            u8::from_str_radix(&s[i..i + 2], 16)
                .map_err(|_| Error::invalid("неправильний hex-рядок"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_and_verify() {
        let id = Identity::from_secret_bytes([7; 32]);
        let sig = id.sign(b"hello");
        assert!(verify(&id.author(), b"hello", &sig));
        assert!(!verify(&id.author(), b"hellO", &sig));
        let other = Identity::from_secret_bytes([8; 32]);
        assert!(!verify(&other.author(), b"hello", &sig));
        assert!(!verify("zz", b"hello", &sig));
    }

    #[test]
    fn hex_roundtrip_and_fingerprint() {
        let id = Identity::from_secret_bytes([1; 32]);
        let back = Identity::from_secret_hex(&id.secret_hex()).unwrap();
        assert_eq!(back.author(), id.author());
        let fp = fingerprint(&id.author());
        assert_eq!(fp.len(), 14);
        assert_eq!(fp.matches('-').count(), 2);
    }

    #[test]
    fn key_file_created_once() {
        let dir = std::env::temp_dir().join(format!("otc-key-{}", random_u64()));
        let p = dir.join("identity.key");
        let (a, created) = Identity::load_or_create(&p).unwrap();
        assert!(created);
        let (b, created2) = Identity::load_or_create(&p).unwrap();
        assert!(!created2);
        assert_eq!(a.author(), b.author());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
