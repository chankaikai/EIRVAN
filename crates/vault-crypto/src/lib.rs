//! Folder encryption (t("加密上锁")), independent of the UI.
//!
//! Format v1 (see `docs/encrypted-folder-format.md`): the folder keeps
//! its name and place, but everything inside is replaced by flat,
//! randomly named `.eenc` ciphertext blobs plus one header file
//! (`.eirvan-lock.json`). A random 32-byte master key encrypts every
//! file and the manifest (relative paths, so file *names* are encrypted
//! too) with XChaCha20-Poly1305; the master key itself is wrapped by a
//! key derived from the password with Argon2id. Changing the password
//! only re-wraps the master key. There is no recovery: without the
//! password the contents are unrecoverable, by design.
//!
//! Encrypt / decrypt build the new tree in a sibling temp directory,
//! verify it (unlock + decrypt everything), then swap directories, so
//! an interruption never leaves a half-encrypted folder behind.

use eirvan_i18n::{t, tf};
use std::path::{Path, PathBuf};

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::{
    KeyInit as _, XChaCha20Poly1305, XNonce,
    aead::{Aead as _, Payload},
};
use serde::{Deserialize, Serialize};

pub const HEADER_NAME: &str = ".eirvan-lock.json";
const FORMAT: &str = "eirvan-encrypted-folder";
const VERSION: u32 = 1;
const BLOB_SUFFIX: &str = ".eenc";
/// Argon2id parameters for new folders: 64 MiB, 3 passes, 1 lane.
/// Stored in the header so they can be raised later without breaking
/// old folders.
const KDF_M_KIB: u32 = 65_536;
const KDF_T: u32 = 3;
const KDF_P: u32 = 1;
pub const MIN_PASSWORD: usize = 8;

#[derive(Debug)]
pub enum CryptoError {
    Io(std::io::Error),
    WrongPassword,
    Damaged(String),
    WeakPassword,
    AlreadyEncrypted,
    NotEncrypted,
    Exists(String),
    NotFound(String),
    BadName,
    Symlink(String),
}

impl std::fmt::Display for CryptoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(v0) => write!(
                f,
                "{}",
                t("读写失败：{0}")
                    .to_owned()
                    .replace("{0}", &v0.to_string())
            ),
            Self::WrongPassword => write!(f, "{}", t("口令错误").to_owned()),
            Self::Damaged(v0) => write!(
                f,
                "{}",
                t("加密文件夹损坏或被篡改：{0}")
                    .to_owned()
                    .replace("{0}", &v0.to_string())
            ),
            Self::WeakPassword => write!(
                f,
                "{}",
                t("口令至少 {MIN_PASSWORD} 位")
                    .to_owned()
                    .replace("{MIN_PASSWORD}", &MIN_PASSWORD.to_string())
            ),
            Self::AlreadyEncrypted => write!(f, "{}", t("这个文件夹已经加密上锁").to_owned()),
            Self::NotEncrypted => write!(f, "{}", t("这个文件夹没有加密").to_owned()),
            Self::Exists(v0) => write!(
                f,
                "{}",
                t("已存在：{0}").to_owned().replace("{0}", &v0.to_string())
            ),
            Self::NotFound(v0) => write!(
                f,
                "{}",
                t("找不到：{0}").to_owned().replace("{0}", &v0.to_string())
            ),
            Self::BadName => write!(f, "{}", t("名称不能为空，也不能包含非法字符").to_owned()),
            Self::Symlink(v0) => write!(
                f,
                "{}",
                t("不支持符号链接：{0}")
                    .to_owned()
                    .replace("{0}", &v0.to_string())
            ),
        }
    }
}

impl std::error::Error for CryptoError {}

impl From<std::io::Error> for CryptoError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

fn damaged(what: impl Into<String>) -> CryptoError {
    CryptoError::Damaged(what.into())
}

#[derive(Serialize, Deserialize)]
struct Header {
    format: String,
    version: u32,
    kdf: Kdf,
    wrap: Wrapped,
    manifest: BlobRef,
}

#[derive(Clone, Serialize, Deserialize)]
struct Kdf {
    algorithm: String,
    m_kib: u32,
    t: u32,
    p: u32,
    salt: String,
}

#[derive(Serialize, Deserialize)]
struct Wrapped {
    nonce: String,
    wrapped_key: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct BlobRef {
    blob: String,
    nonce: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct Manifest {
    version: u32,
    entries: Vec<Entry>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    /// Vault-style relative path with `/` separators.
    path: String,
    is_dir: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    blob: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    nonce: Option<String>,
    #[serde(default)]
    size: u64,
}

/// One decrypted directory entry, as shown in the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlainEntry {
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
}

fn random<const N: usize>() -> Result<[u8; N], CryptoError> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| damaged(t("无法生成随机数")))?;
    Ok(bytes)
}

fn blob_name() -> Result<String, CryptoError> {
    Ok(format!("{}{BLOB_SUFFIX}", hex::encode(random::<16>()?)))
}

fn derive_kek(password: &str, kdf: &Kdf) -> Result<[u8; 32], CryptoError> {
    let salt = hex::decode(&kdf.salt).map_err(|_| damaged(t("盐损坏")))?;
    let params =
        Params::new(kdf.m_kib, kdf.t, kdf.p, Some(32)).map_err(|_| damaged(t("KDF 参数损坏")))?;
    let mut kek = [0; 32];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), &salt, &mut kek)
        .map_err(|_| damaged(t("密钥派生失败")))?;
    Ok(kek)
}

fn encrypt_with(
    key: &[u8; 32],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<(String, Vec<u8>), CryptoError> {
    let nonce = random::<24>()?;
    let cipher = XChaCha20Poly1305::new_from_slice(key).map_err(|_| damaged(t("密钥损坏")))?;
    let ciphertext = cipher
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| damaged(t("加密失败")))?;
    Ok((hex::encode(nonce), ciphertext))
}

fn decrypt_with(
    key: &[u8; 32],
    aad: &[u8],
    nonce_hex: &str,
    ciphertext: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    let mut nonce = [0; 24];
    hex::decode_to_slice(nonce_hex, &mut nonce).map_err(|_| damaged(t("随机数损坏")))?;
    let cipher = XChaCha20Poly1305::new_from_slice(key).map_err(|_| damaged(t("密钥损坏")))?;
    cipher
        .decrypt(
            &XNonce::from(nonce),
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map_err(|_| damaged(t("密文校验失败（被篡改或损坏）")))
}

fn zeroize(bytes: &mut [u8]) {
    for byte in bytes.iter_mut() {
        *byte = 0;
    }
    std::hint::black_box(bytes);
}

pub mod share;
pub mod van;

/// True when `dir` is an encrypted folder (header present).
pub fn is_encrypted(dir: &Path) -> bool {
    dir.join(HEADER_NAME).is_file()
}

fn read_header(dir: &Path) -> Result<Header, CryptoError> {
    let bytes = std::fs::read(dir.join(HEADER_NAME))?;
    let header: Header = serde_json::from_slice(&bytes).map_err(|_| damaged(t("加密头损坏")))?;
    if header.format != FORMAT || header.version != VERSION {
        return Err(damaged(tf(
            "不支持的加密格式版本 {}",
            &[("", (header.version).to_string())],
        )));
    }
    Ok(header)
}

fn write_header(dir: &Path, header: &Header) -> Result<(), CryptoError> {
    let text = serde_json::to_string_pretty(header).map_err(|_| damaged(t("加密头序列化失败")))?;
    let tmp = dir.join(".eirvan-lock.json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, dir.join(HEADER_NAME))?;
    Ok(())
}

fn wrap_master(password: &str, master: &[u8; 32]) -> Result<(Kdf, Wrapped), CryptoError> {
    let kdf = Kdf {
        algorithm: "argon2id".into(),
        m_kib: KDF_M_KIB,
        t: KDF_T,
        p: KDF_P,
        salt: hex::encode(random::<16>()?),
    };
    let mut kek = derive_kek(password, &kdf)?;
    let (nonce, wrapped_key) = encrypt_with(&kek, b"eirvan-wrap-v1", master)?;
    zeroize(&mut kek);
    Ok((
        kdf,
        Wrapped {
            nonce,
            wrapped_key: hex::encode(wrapped_key),
        },
    ))
}

fn unwrap_master(password: &str, header: &Header) -> Result<[u8; 32], CryptoError> {
    let mut kek = derive_kek(password, &header.kdf)?;
    let wrapped = hex::decode(&header.wrap.wrapped_key).map_err(|_| damaged(t("包裹密钥损坏")))?;
    let result = decrypt_with(&kek, b"eirvan-wrap-v1", &header.wrap.nonce, &wrapped);
    zeroize(&mut kek);
    let master = result.map_err(|_| CryptoError::WrongPassword)?;
    master.try_into().map_err(|_| damaged(t("主密钥长度损坏")))
}

/// An unlocked encrypted folder held in memory for the session. The
/// master key is zeroized on drop; locking = dropping this value.
/// Nothing plaintext is written to disk while unlocked: reads decrypt
/// in memory, saves re-encrypt.
pub struct UnlockedFolder {
    root: PathBuf,
    master: [u8; 32],
    manifest: Manifest,
}

impl Drop for UnlockedFolder {
    fn drop(&mut self) {
        zeroize(&mut self.master);
    }
}

impl std::fmt::Debug for UnlockedFolder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UnlockedFolder")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl UnlockedFolder {
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn entries(&self) -> Vec<PlainEntry> {
        self.manifest
            .entries
            .iter()
            .map(|entry| PlainEntry {
                path: entry.path.clone(),
                is_dir: entry.is_dir,
                size: entry.size,
            })
            .collect()
    }

    fn entry(&self, rel: &str) -> Option<&Entry> {
        self.manifest.entries.iter().find(|entry| entry.path == rel)
    }

    pub fn exists(&self, rel: &str) -> bool {
        self.entry(rel).is_some()
    }

    /// Decrypts one file in memory. Tampered ciphertext is rejected by
    /// the AEAD tag.
    pub fn read_file(&self, rel: &str) -> Result<Vec<u8>, CryptoError> {
        let entry = self
            .entry(rel)
            .filter(|entry| !entry.is_dir)
            .ok_or_else(|| CryptoError::NotFound(rel.to_owned()))?;
        let blob = entry
            .blob
            .as_deref()
            .ok_or_else(|| damaged(t("清单缺密文")))?;
        let nonce = entry
            .nonce
            .as_deref()
            .ok_or_else(|| damaged(t("清单缺随机数")))?;
        let ciphertext = std::fs::read(self.root.join(blob))?;
        decrypt_with(&self.master, rel.as_bytes(), nonce, &ciphertext)
    }

    fn store_manifest(&mut self) -> Result<(), CryptoError> {
        let plaintext =
            serde_json::to_vec(&self.manifest).map_err(|_| damaged(t("清单序列化失败")))?;
        let (nonce, ciphertext) = encrypt_with(&self.master, b"eirvan-manifest-v1", &plaintext)?;
        let mut header = read_header(&self.root)?;
        let blob = blob_name()?;
        let tmp = self.root.join(format!("{blob}.tmp"));
        std::fs::write(&tmp, &ciphertext)?;
        std::fs::rename(&tmp, self.root.join(&blob))?;
        let old = header.manifest.blob.clone();
        header.manifest = BlobRef { blob, nonce };
        write_header(&self.root, &header)?;
        if old != header.manifest.blob {
            let _ = std::fs::remove_file(self.root.join(old));
        }
        Ok(())
    }

    /// Encrypts `bytes` as `rel` (creating or replacing), atomically:
    /// new blob first, manifest second, old blob removed last.
    pub fn write_file(&mut self, rel: &str, bytes: &[u8]) -> Result<(), CryptoError> {
        check_rel(rel)?;
        if self.entry(rel).is_some_and(|entry| entry.is_dir) {
            return Err(CryptoError::Exists(rel.to_owned()));
        }
        let (nonce, ciphertext) = encrypt_with(&self.master, rel.as_bytes(), bytes)?;
        let blob = blob_name()?;
        let tmp = self.root.join(format!("{blob}.tmp"));
        std::fs::write(&tmp, &ciphertext)?;
        std::fs::rename(&tmp, self.root.join(&blob))?;
        let old_blob = self.entry(rel).and_then(|entry| entry.blob.clone());
        match self
            .manifest
            .entries
            .iter_mut()
            .find(|entry| entry.path == rel)
        {
            Some(entry) => {
                entry.blob = Some(blob);
                entry.nonce = Some(nonce);
                entry.size = bytes.len() as u64;
            }
            None => self.manifest.entries.push(Entry {
                path: rel.to_owned(),
                is_dir: false,
                blob: Some(blob),
                nonce: Some(nonce),
                size: bytes.len() as u64,
            }),
        }
        self.store_manifest()?;
        if let Some(old) = old_blob {
            let _ = std::fs::remove_file(self.root.join(old));
        }
        Ok(())
    }

    pub fn create_dir(&mut self, rel: &str) -> Result<(), CryptoError> {
        check_rel(rel)?;
        if self.exists(rel) {
            return Err(CryptoError::Exists(rel.to_owned()));
        }
        self.manifest.entries.push(Entry {
            path: rel.to_owned(),
            is_dir: true,
            blob: None,
            nonce: None,
            size: 0,
        });
        self.store_manifest()
    }

    /// Deletes a file or a whole subtree inside the encrypted folder.
    pub fn delete(&mut self, rel: &str) -> Result<(), CryptoError> {
        if !self.exists(rel) {
            return Err(CryptoError::NotFound(rel.to_owned()));
        }
        let prefix = format!("{rel}/");
        let mut blobs = Vec::new();
        self.manifest.entries.retain(|entry| {
            let hit = entry.path == rel || entry.path.starts_with(&prefix);
            if hit && let Some(blob) = &entry.blob {
                blobs.push(blob.clone());
            }
            !hit
        });
        self.store_manifest()?;
        for blob in blobs {
            let _ = std::fs::remove_file(self.root.join(blob));
        }
        Ok(())
    }

    /// Renames an entry (and its subtree). File contents are re-bound
    /// to the new path (AAD), so blobs are re-encrypted.
    pub fn rename(&mut self, rel: &str, new_rel: &str) -> Result<(), CryptoError> {
        check_rel(new_rel)?;
        if !self.exists(rel) {
            return Err(CryptoError::NotFound(rel.to_owned()));
        }
        if self.exists(new_rel) {
            return Err(CryptoError::Exists(new_rel.to_owned()));
        }
        let prefix = format!("{rel}/");
        let affected: Vec<String> = self
            .manifest
            .entries
            .iter()
            .filter(|entry| entry.path == rel || entry.path.starts_with(&prefix))
            .map(|entry| entry.path.clone())
            .collect();
        for old in affected {
            let new = format!("{new_rel}{}", &old[rel.len()..]);
            let is_dir = self.entry(&old).is_some_and(|entry| entry.is_dir);
            if is_dir {
                if let Some(entry) = self
                    .manifest
                    .entries
                    .iter_mut()
                    .find(|entry| entry.path == old)
                {
                    entry.path = new;
                }
            } else {
                let bytes = self.read_file(&old)?;
                // Write under the new name first, then drop the old.
                self.write_file(&new, &bytes)?;
                self.delete(&old)?;
            }
        }
        self.store_manifest()
    }

    /// Re-wraps the master key under a new password. The current
    /// password must verify first; file blobs are untouched.
    pub fn change_password(
        &mut self,
        current: &str,
        new_password: &str,
    ) -> Result<(), CryptoError> {
        if new_password.chars().count() < MIN_PASSWORD {
            return Err(CryptoError::WeakPassword);
        }
        let mut header = read_header(&self.root)?;
        let mut verified = unwrap_master(current, &header)?;
        let matches = verified == self.master;
        zeroize(&mut verified);
        if !matches {
            return Err(CryptoError::WrongPassword);
        }
        let (kdf, wrap) = wrap_master(new_password, &self.master)?;
        header.kdf = kdf;
        header.wrap = wrap;
        write_header(&self.root, &header)
    }
}

fn check_rel(rel: &str) -> Result<(), CryptoError> {
    if rel.is_empty()
        || rel.starts_with('/')
        || rel.contains('\\')
        || rel
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(CryptoError::BadName);
    }
    Ok(())
}

/// Unlocks an encrypted folder for this session.
pub fn unlock(dir: &Path, password: &str) -> Result<UnlockedFolder, CryptoError> {
    if !is_encrypted(dir) {
        return Err(CryptoError::NotEncrypted);
    }
    let header = read_header(dir)?;
    let master = unwrap_master(password, &header)?;
    let ciphertext = std::fs::read(dir.join(&header.manifest.blob))?;
    let plaintext = decrypt_with(
        &master,
        b"eirvan-manifest-v1",
        &header.manifest.nonce,
        &ciphertext,
    )?;
    let manifest: Manifest =
        serde_json::from_slice(&plaintext).map_err(|_| damaged(t("清单损坏")))?;
    if manifest.version != VERSION {
        return Err(damaged(t("清单版本不支持")));
    }
    Ok(UnlockedFolder {
        root: dir.to_owned(),
        master,
        manifest,
    })
}

fn collect_plain(
    dir: &Path,
    rel: &str,
    out: &mut Vec<(String, bool, PathBuf)>,
) -> Result<(), CryptoError> {
    let mut children: Vec<_> = std::fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    children.sort_by_key(|entry| entry.file_name());
    for child in children {
        let name = child.file_name().to_string_lossy().into_owned();
        let child_rel = if rel.is_empty() {
            name
        } else {
            format!("{rel}/{name}")
        };
        let kind = child.file_type()?;
        if kind.is_symlink() {
            return Err(CryptoError::Symlink(child_rel));
        }
        if kind.is_dir() {
            out.push((child_rel.clone(), true, child.path()));
            collect_plain(&child.path(), &child_rel, out)?;
        } else {
            out.push((child_rel, false, child.path()));
        }
    }
    Ok(())
}

fn sibling_temp(dir: &Path, tag: &str) -> Result<PathBuf, CryptoError> {
    let parent = dir.parent().unwrap_or(Path::new("."));
    let name = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "folder".into());
    Ok(parent.join(format!(
        ".{name}.eirvan-{tag}-{}",
        hex::encode(random::<6>()?)
    )))
}

/// Swaps `built` into `dir`'s place, keeping the old tree until the new
/// one is in place; rolls back on failure.
fn swap_in(dir: &Path, built: &Path) -> Result<(), CryptoError> {
    let backup = sibling_temp(dir, "backup")?;
    std::fs::rename(dir, &backup)?;
    if let Err(error) = std::fs::rename(built, dir) {
        let _ = std::fs::rename(&backup, dir);
        return Err(error.into());
    }
    // The old tree (plaintext when encrypting) is deleted permanently,
    // never sent to the recycle bin where it would stay readable.
    if backup.is_dir() {
        std::fs::remove_dir_all(&backup)?;
    } else if backup.exists() {
        std::fs::remove_file(&backup)?;
    }
    Ok(())
}

/// Encrypts a plain folder in place and returns it unlocked.
/// The password is never stored; forgetting it means the contents are
/// unrecoverable.
pub fn encrypt_folder(dir: &Path, password: &str) -> Result<UnlockedFolder, CryptoError> {
    if password.chars().count() < MIN_PASSWORD {
        return Err(CryptoError::WeakPassword);
    }
    if is_encrypted(dir) {
        return Err(CryptoError::AlreadyEncrypted);
    }
    if !dir.is_dir() {
        return Err(CryptoError::NotFound(dir.display().to_string()));
    }
    let mut plain = Vec::new();
    collect_plain(dir, "", &mut plain)?;

    let built = sibling_temp(dir, "encrypt")?;
    let result = build_encrypted(&built, &plain, password);
    if let Err(error) = result {
        let _ = std::fs::remove_dir_all(&built);
        return Err(error);
    }
    // Verify before swapping: unlock the built tree and decrypt every
    // file, comparing sizes with the plaintext originals.
    let verified = (|| -> Result<(), CryptoError> {
        let unlocked = unlock(&built, password)?;
        for (rel, is_dir, path) in &plain {
            if !is_dir {
                let bytes = unlocked.read_file(rel)?;
                if bytes != std::fs::read(path)? {
                    return Err(damaged(t("加密校验不一致")));
                }
            }
        }
        Ok(())
    })();
    if let Err(error) = verified {
        let _ = std::fs::remove_dir_all(&built);
        return Err(error);
    }
    swap_in(dir, &built)?;
    unlock(dir, password)
}

fn build_encrypted(
    built: &Path,
    plain: &[(String, bool, PathBuf)],
    password: &str,
) -> Result<(), CryptoError> {
    std::fs::create_dir_all(built)?;
    let mut master = random::<32>()?;
    let mut entries = Vec::new();
    for (rel, is_dir, path) in plain {
        if *is_dir {
            entries.push(Entry {
                path: rel.clone(),
                is_dir: true,
                blob: None,
                nonce: None,
                size: 0,
            });
        } else {
            let bytes = std::fs::read(path)?;
            let (nonce, ciphertext) = encrypt_with(&master, rel.as_bytes(), &bytes)?;
            let blob = blob_name()?;
            std::fs::write(built.join(&blob), &ciphertext)?;
            entries.push(Entry {
                path: rel.clone(),
                is_dir: false,
                blob: Some(blob),
                nonce: Some(nonce),
                size: bytes.len() as u64,
            });
        }
    }
    let manifest = Manifest {
        version: VERSION,
        entries,
    };
    let plaintext = serde_json::to_vec(&manifest).map_err(|_| damaged(t("清单序列化失败")))?;
    let (nonce, ciphertext) = encrypt_with(&master, b"eirvan-manifest-v1", &plaintext)?;
    let blob = blob_name()?;
    std::fs::write(built.join(&blob), &ciphertext)?;
    let (kdf, wrap) = wrap_master(password, &master)?;
    zeroize(&mut master);
    write_header(
        built,
        &Header {
            format: FORMAT.into(),
            version: VERSION,
            kdf,
            wrap,
            manifest: BlobRef { blob, nonce },
        },
    )
}

/// Decrypts an unlocked folder back to plaintext in place
/// (解除加密). Verified in a temp tree before swapping.
pub fn decrypt_folder(unlocked: &UnlockedFolder) -> Result<(), CryptoError> {
    let dir = unlocked.root.clone();
    let built = sibling_temp(&dir, "decrypt")?;
    let result = (|| -> Result<(), CryptoError> {
        std::fs::create_dir_all(&built)?;
        for entry in unlocked.entries() {
            let target = built.join(&entry.path);
            if entry.is_dir {
                std::fs::create_dir_all(&target)?;
            } else {
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&target, unlocked.read_file(&entry.path)?)?;
            }
        }
        Ok(())
    })();
    if let Err(error) = result {
        let _ = std::fs::remove_dir_all(&built);
        return Err(error);
    }
    swap_in(&dir, &built)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn encrypt_unlock_edit_decrypt_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("秘密笔记");
        write(&folder.join("日记.md"), "今天的秘密\n".as_bytes());
        write(&folder.join("子目录/附件.bin"), &[1, 2, 3, 4]);
        std::fs::create_dir_all(folder.join("空文件夹")).unwrap();

        let mut unlocked = encrypt_folder(&folder, "correct horse").unwrap();
        assert!(is_encrypted(&folder));
        // On disk: only the header and random .eenc blobs; neither file
        // names nor contents are readable.
        let names: Vec<String> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            names
                .iter()
                .all(|name| name == HEADER_NAME || name.ends_with(BLOB_SUFFIX))
        );
        assert!(!names.iter().any(|name| name.contains("日记")));
        for name in &names {
            let bytes = std::fs::read(folder.join(name)).unwrap();
            assert!(!bytes.windows(6).any(|window| window == "秘密".as_bytes()));
        }
        assert_eq!(
            unlocked.read_file("日记.md").unwrap(),
            "今天的秘密\n".as_bytes()
        );

        // Edit while unlocked: saving stays ciphertext on disk.
        unlocked
            .write_file("日记.md", "改过了\n".as_bytes())
            .unwrap();
        unlocked
            .write_file("新笔记.md", "新的\n".as_bytes())
            .unwrap();
        unlocked.create_dir("新目录").unwrap();
        unlocked.rename("新笔记.md", "新目录/改名.md").unwrap();
        drop(unlocked);

        let mut unlocked = unlock(&folder, "correct horse").unwrap();
        assert_eq!(
            unlocked.read_file("日记.md").unwrap(),
            "改过了\n".as_bytes()
        );
        assert_eq!(
            unlocked.read_file("新目录/改名.md").unwrap(),
            "新的\n".as_bytes()
        );
        assert!(unlocked.exists("空文件夹"));

        // Change password: old stops working, new works.
        unlocked
            .change_password("correct horse", "new password 123")
            .unwrap();
        drop(unlocked);
        assert!(matches!(
            unlock(&folder, "correct horse"),
            Err(CryptoError::WrongPassword)
        ));
        let unlocked = unlock(&folder, "new password 123").unwrap();

        decrypt_folder(&unlocked).unwrap();
        drop(unlocked);
        assert!(!is_encrypted(&folder));
        assert_eq!(
            std::fs::read_to_string(folder.join("日记.md")).unwrap(),
            "改过了\n"
        );
        assert_eq!(
            std::fs::read(folder.join("子目录/附件.bin")).unwrap(),
            [1, 2, 3, 4]
        );
        assert!(folder.join("空文件夹").is_dir());
    }

    #[test]
    fn wrong_password_and_tamper_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("locked");
        write(&folder.join("a.md"), b"hello");
        let unlocked = encrypt_folder(&folder, "password-1").unwrap();
        drop(unlocked);
        assert!(matches!(
            unlock(&folder, "password-2"),
            Err(CryptoError::WrongPassword)
        ));
        assert!(matches!(
            encrypt_folder(&folder, "password-1"),
            Err(CryptoError::AlreadyEncrypted)
        ));

        // Flip a byte in a file blob: AEAD must reject it.
        let unlocked = unlock(&folder, "password-1").unwrap();
        let blob = unlocked
            .manifest
            .entries
            .iter()
            .find(|entry| entry.path == "a.md")
            .unwrap()
            .blob
            .clone()
            .unwrap();
        let blob_path = folder.join(blob);
        let mut bytes = std::fs::read(&blob_path).unwrap();
        bytes[0] ^= 1;
        std::fs::write(&blob_path, bytes).unwrap();
        assert!(matches!(
            unlocked.read_file("a.md"),
            Err(CryptoError::Damaged(_))
        ));
    }

    #[test]
    fn weak_password_refused_and_plain_folder_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("plain");
        write(&folder.join("a.md"), b"x");
        assert!(matches!(
            encrypt_folder(&folder, "short"),
            Err(CryptoError::WeakPassword)
        ));
        assert_eq!(std::fs::read(folder.join("a.md")).unwrap(), b"x");
        assert!(matches!(
            unlock(&folder, "whatever-1"),
            Err(CryptoError::NotEncrypted)
        ));
    }
}
