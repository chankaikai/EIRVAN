//! Encrypted share files (`.eshare`): one document packed for
//! sending to someone else, opened with a password both sides
//! agree on out of band. Same cryptography as encrypted folders —
//! Argon2id derives the key from the password, XChaCha20-Poly1305
//! encrypts name + content together, so the file name inside is
//! not visible either. No recovery: wrong password or a tampered
//! file simply fails to open, by design.
//!
//! Layout: magic `EIRVAN-SHARE-1\n`, u32 little-endian header
//! length, JSON header (KDF params + salt + nonce), ciphertext.
//! The plaintext is `u32 name length | name bytes | content`.

use super::{
    CryptoError, KDF_M_KIB, KDF_P, KDF_T, Kdf, MIN_PASSWORD, decrypt_with, derive_kek,
    encrypt_with, random, zeroize,
};
use eirvan_i18n::t;
use serde::{Deserialize, Serialize};

pub const SHARE_EXTENSION: &str = "eshare";
const MAGIC: &[u8] = b"EIRVAN-SHARE-1\n";
const AAD: &[u8] = b"eirvan-share-v1";
/// Refuse absurd shares up front (a note is never this big).
pub const MAX_SHARE_BYTES: usize = 256 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct ShareHeader {
    kdf: Kdf,
    nonce: String,
}

pub fn is_share_file(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC)
}

/// Encrypts `content` (with its display `name`) under `password`.
pub fn encrypt_share(name: &str, content: &[u8], password: &str) -> Result<Vec<u8>, CryptoError> {
    if password.chars().count() < MIN_PASSWORD {
        return Err(CryptoError::WeakPassword);
    }
    if content.len() > MAX_SHARE_BYTES {
        return Err(super::damaged(t("文档太大，无法加密分享")));
    }
    let kdf = Kdf {
        algorithm: "argon2id".into(),
        m_kib: KDF_M_KIB,
        t: KDF_T,
        p: KDF_P,
        salt: hex::encode(random::<16>()?),
    };
    let mut plaintext = Vec::with_capacity(4 + name.len() + content.len());
    plaintext.extend_from_slice(&(name.len() as u32).to_le_bytes());
    plaintext.extend_from_slice(name.as_bytes());
    plaintext.extend_from_slice(content);
    let mut key = derive_kek(password, &kdf)?;
    let encrypted = encrypt_with(&key, AAD, &plaintext);
    zeroize(&mut key);
    let (nonce, ciphertext) = encrypted?;
    let header = serde_json::to_vec(&ShareHeader { kdf, nonce })
        .map_err(|_| super::damaged(t("加密头序列化失败")))?;
    let mut out = Vec::with_capacity(MAGIC.len() + 4 + header.len() + ciphertext.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(header.len() as u32).to_le_bytes());
    out.extend_from_slice(&header);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

/// Decrypts a share file back to `(name, content)`.
/// Wrong password and tampering are indistinguishable (AEAD), and
/// both report as [`CryptoError::WrongPassword`] so the UI can say
/// "口令错误或文件已损坏" in one breath.
pub fn decrypt_share(bytes: &[u8], password: &str) -> Result<(String, Vec<u8>), CryptoError> {
    if bytes.len() > MAX_SHARE_BYTES + 1024 * 1024 {
        return Err(super::damaged(t("加密分享文件太大")));
    }
    let rest = bytes
        .strip_prefix(MAGIC)
        .ok_or_else(|| super::damaged(t("这不是 EIRVAN 加密分享文件（.eshare）")))?;
    if rest.len() < 4 {
        return Err(super::damaged(t("加密分享文件损坏")));
    }
    let header_len = u32::from_le_bytes(rest[..4].try_into().unwrap()) as usize;
    let header_bytes = rest
        .get(4..4 + header_len)
        .ok_or_else(|| super::damaged(t("加密分享文件损坏")))?;
    let header: ShareHeader =
        serde_json::from_slice(header_bytes).map_err(|_| super::damaged(t("加密分享文件损坏")))?;
    if header.kdf.algorithm != "argon2id"
        || header.kdf.m_kib > 1024 * 1024
        || header.kdf.t > 100
        || header.kdf.p > 64
    {
        // A hostile header must not turn opening into a memory bomb.
        return Err(super::damaged(t("加密分享文件损坏")));
    }
    let ciphertext = &rest[4 + header_len..];
    let mut key = derive_kek(password, &header.kdf)?;
    let decrypted = decrypt_with(&key, AAD, &header.nonce, ciphertext);
    zeroize(&mut key);
    let plaintext = decrypted.map_err(|_| CryptoError::WrongPassword)?;
    if plaintext.len() < 4 {
        return Err(super::damaged(t("加密分享文件损坏")));
    }
    let name_len = u32::from_le_bytes(plaintext[..4].try_into().unwrap()) as usize;
    let name_bytes = plaintext
        .get(4..4 + name_len)
        .ok_or_else(|| super::damaged(t("加密分享文件损坏")))?;
    let name = String::from_utf8_lossy(name_bytes).into_owned();
    Ok((name, plaintext[4 + name_len..].to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn share_round_trip_wrong_password_and_tamper() {
        let bytes = encrypt_share("周报.md", "# 周报\n正文".as_bytes(), "correct horse").unwrap();
        assert!(is_share_file(&bytes));
        // Neither name nor content is visible in the file.
        assert!(
            !bytes
                .windows(3)
                .any(|w| w == "周报".as_bytes()[..3].as_ref())
        );
        let (name, content) = decrypt_share(&bytes, "correct horse").unwrap();
        assert_eq!(name, "周报.md");
        assert_eq!(content, "# 周报\n正文".as_bytes());
        assert!(matches!(
            decrypt_share(&bytes, "wrong password"),
            Err(CryptoError::WrongPassword)
        ));
        let mut tampered = bytes.clone();
        *tampered.last_mut().unwrap() ^= 1;
        assert!(decrypt_share(&tampered, "correct horse").is_err());
        assert!(matches!(
            encrypt_share("a.md", b"x", "short"),
            Err(CryptoError::WeakPassword)
        ));
        assert!(decrypt_share(b"not a share", "whatever1").is_err());
    }
}
