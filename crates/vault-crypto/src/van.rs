//! Password-protected single `.van` files.
//!
//! The whole `.van` ZIP container (body, assets, annotations and
//! history) is encrypted as one blob, so nothing inside — not even
//! entry names — is visible without the password. The file keeps the
//! `.van` extension; the magic header distinguishes a protected file
//! from a plain container, and opening one asks for the password.
//! Same cryptography as encrypted folders and `.eshare` files:
//! Argon2id derives the key, XChaCha20-Poly1305 encrypts. No
//! recovery: a forgotten password means the file cannot be opened.
//!
//! Layout: magic `EIRVAN-VAN-LOCK-1\n`, u32 little-endian header
//! length, JSON header (KDF params + salt + nonce), ciphertext of
//! the plain `.van` container bytes.

use super::{
    CryptoError, KDF_M_KIB, KDF_P, KDF_T, Kdf, MIN_PASSWORD, decrypt_with, derive_kek,
    encrypt_with, random, zeroize,
};
use eirvan_i18n::t;
use serde::{Deserialize, Serialize};

const MAGIC: &[u8] = b"EIRVAN-VAN-LOCK-1\n";
const AAD: &[u8] = b"eirvan-van-lock-v1";
/// Refuse absurd files up front (a .van is never this big).
pub const MAX_VAN_BYTES: usize = 1024 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct VanHeader {
    kdf: Kdf,
    nonce: String,
}

/// True when `bytes` start with the protected-.van magic. Only the
/// first bytes are needed, so callers can sniff a file cheaply.
pub fn is_password_van(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC)
}

/// Encrypts plain `.van` container bytes under `password`.
pub fn encrypt_van(container: &[u8], password: &str) -> Result<Vec<u8>, CryptoError> {
    if password.chars().count() < MIN_PASSWORD {
        return Err(CryptoError::WeakPassword);
    }
    if container.len() > MAX_VAN_BYTES {
        return Err(super::damaged(t(".van 文件太大，无法设置密码")));
    }
    if !container.starts_with(b"PK") {
        return Err(super::damaged(t("这不是有效的 .van 文件")));
    }
    let kdf = Kdf {
        algorithm: "argon2id".into(),
        m_kib: KDF_M_KIB,
        t: KDF_T,
        p: KDF_P,
        salt: hex::encode(random::<16>()?),
    };
    let mut key = derive_kek(password, &kdf)?;
    let encrypted = encrypt_with(&key, AAD, container);
    zeroize(&mut key);
    let (nonce, ciphertext) = encrypted?;
    let header = serde_json::to_vec(&VanHeader { kdf, nonce })
        .map_err(|_| super::damaged(t("加密头序列化失败")))?;
    let mut out = Vec::with_capacity(MAGIC.len() + 4 + header.len() + ciphertext.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(header.len() as u32).to_le_bytes());
    out.extend_from_slice(&header);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

/// Decrypts a protected `.van` back to the plain container bytes.
/// Wrong password and tampering are indistinguishable (AEAD) and
/// both report as [`CryptoError::WrongPassword`].
pub fn decrypt_van(bytes: &[u8], password: &str) -> Result<Vec<u8>, CryptoError> {
    if bytes.len() > MAX_VAN_BYTES + 1024 * 1024 {
        return Err(super::damaged(t("带密码的 .van 文件太大")));
    }
    let rest = bytes
        .strip_prefix(MAGIC)
        .ok_or_else(|| super::damaged(t("这不是带密码的 .van 文件")))?;
    if rest.len() < 4 {
        return Err(super::damaged(t("带密码的 .van 文件损坏")));
    }
    let header_len = u32::from_le_bytes(rest[..4].try_into().unwrap()) as usize;
    let header_bytes = rest
        .get(4..4 + header_len)
        .ok_or_else(|| super::damaged(t("带密码的 .van 文件损坏")))?;
    let header: VanHeader = serde_json::from_slice(header_bytes)
        .map_err(|_| super::damaged(t("带密码的 .van 文件损坏")))?;
    if header.kdf.algorithm != "argon2id"
        || header.kdf.m_kib > 1024 * 1024
        || header.kdf.t > 100
        || header.kdf.p > 64
    {
        // A hostile header must not turn opening into a memory bomb.
        return Err(super::damaged(t("带密码的 .van 文件损坏")));
    }
    let ciphertext = &rest[4 + header_len..];
    let mut key = derive_kek(password, &header.kdf)?;
    let decrypted = decrypt_with(&key, AAD, &header.nonce, ciphertext);
    zeroize(&mut key);
    let container = decrypted.map_err(|_| CryptoError::WrongPassword)?;
    if !container.starts_with(b"PK") {
        return Err(super::damaged(t("带密码的 .van 文件损坏")));
    }
    Ok(container)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn van_password_round_trip_wrong_password_and_tamper() {
        let container = b"PK\x03\x04 fake van container with secret body";
        let bytes = encrypt_van(container, "correct horse").unwrap();
        assert!(is_password_van(&bytes));
        assert!(!is_password_van(container));
        // The body is not visible in the protected file.
        assert!(!bytes.windows(6).any(|w| w == b"secret".as_slice()));
        assert_eq!(decrypt_van(&bytes, "correct horse").unwrap(), container);
        assert!(matches!(
            decrypt_van(&bytes, "wrong password"),
            Err(CryptoError::WrongPassword)
        ));
        let mut tampered = bytes.clone();
        *tampered.last_mut().unwrap() ^= 1;
        assert!(decrypt_van(&tampered, "correct horse").is_err());
        assert!(matches!(
            encrypt_van(container, "short"),
            Err(CryptoError::WeakPassword)
        ));
        assert!(encrypt_van(b"not a zip", "correct horse").is_err());
        assert!(decrypt_van(container, "correct horse").is_err());
    }
}
