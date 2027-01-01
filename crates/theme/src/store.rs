//! Theme store: a browsable catalog of theme packages.
//!
//! Two sources share one shape ([`StoreEntry`]):
//!
//! - the **built-in curated catalog** ([`builtin_catalog`]) ships in
//!   the binary, so the store works with no server at all — entries
//!   carry their package inline and install in one click;
//! - an **online catalog** is a JSON document ([`Catalog`]) fetched
//!   from a URL (see [`CATALOG_URLS`], overridable from the signed
//!   update manifest). Online entries either embed the package or
//!   point at a `download_url`; either way the package bytes must
//!   carry a blake3 hash and/or an Ed25519 signature in the catalog
//!   and are verified before anything is installed
//!   ([`verify_package_bytes`]). A package with neither is refused:
//!   themes are pure data, but a store must not become a silent
//!   swap-in channel.
//!
//! Installed packages land in the user-data `themes/` folder
//! ([`install`]/[`load_installed`]) so they survive restarts, travel
//! with the user-data export, and show up beside the built-ins in
//! the theme picker.

use std::path::{Path, PathBuf};

use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};

use crate::{Mode, ThemeError, ThemePackage, builtin};
use eirvan_i18n::t;

/// Online catalog schema version.
pub const CATALOG_SCHEMA: u32 = 1;
/// Catalog size cap: a few hundred entries of metadata, never MBs.
pub const MAX_CATALOG_BYTES: usize = 1024 * 1024;
/// Entry cap so a hostile catalog cannot stall the settings page.
pub const MAX_CATALOG_ENTRIES: usize = 200;

/// Where the online theme catalog is fetched from when the signed
/// update manifest does not override it (`theme_store_url` config).
/// Domestic mirror first, same convention as the update channels.
/// The file does not exist yet — fetching fails soft and the
/// built-in catalog stays browsable; the UI says so plainly.
pub const CATALOG_URLS: [&str; 2] = [
    "https://gitee.com/lu-chen-0213/eirvan/raw/main/release/theme-store.json",
    "https://raw.githubusercontent.com/chankaikai/EIRVAN/main/release/theme-store.json",
];

/// One store listing. `package` is set for built-in entries (and may
/// be set online for small themes); otherwise `download_url` points
/// at the package JSON and `blake3`/`signature` pin its bytes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoreEntry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub version: String,
    pub mode: Mode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<ThemePackage>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub download_url: String,
    /// Hex blake3 of the package JSON bytes (online entries).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub blake3: String,
    /// Hex Ed25519 signature over the package JSON bytes, made by
    /// the publisher key (the same key that signs update manifests).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub signature: String,
}

impl StoreEntry {
    /// True when the package travels inside the catalog/binary and
    /// installing needs no network.
    pub fn is_bundled(&self) -> bool {
        self.package.is_some()
    }
}

/// The online catalog document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Catalog {
    pub schema: u32,
    #[serde(default)]
    pub themes: Vec<StoreEntry>,
}

#[derive(Debug)]
pub enum StoreError {
    TooLarge,
    Json(serde_json::Error),
    BadSchema(u32),
    Invalid(String),
    Theme(ThemeError),
    HashMismatch,
    BadSignature,
    NoKey,
    Unverified,
    IdMismatch,
    Io(std::io::Error),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge => write!(f, "{}", t("商店目录太大，已拒绝")),
            Self::Json(error) => write!(
                f,
                "{}",
                t("商店目录损坏：{0}")
                    .to_owned()
                    .replace("{0}", &error.to_string())
            ),
            Self::BadSchema(schema) => write!(
                f,
                "{}",
                t("商店目录版本 {0} 不受支持")
                    .to_owned()
                    .replace("{0}", &schema.to_string())
            ),
            Self::Invalid(message) => write!(
                f,
                "{}",
                t("商店条目无效：{0}").to_owned().replace("{0}", message)
            ),
            Self::Theme(error) => write!(f, "{error}"),
            Self::HashMismatch => write!(f, "{}", t("主题包校验失败：哈希不一致，已拒绝安装")),
            Self::BadSignature => write!(f, "{}", t("主题包校验失败：签名无效，已拒绝安装")),
            Self::NoKey => write!(
                f,
                "{}",
                t("尚未配置发布者公钥，无法校验签名主题包，已拒绝安装")
            ),
            Self::Unverified => write!(f, "{}", t("在线主题包缺少哈希和签名，已拒绝安装")),
            Self::IdMismatch => write!(f, "{}", t("主题包 id 与目录条目不一致，已拒绝安装")),
            Self::Io(error) => write!(
                f,
                "{}",
                t("读写失败：{0}")
                    .to_owned()
                    .replace("{0}", &error.to_string())
            ),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<serde_json::Error> for StoreError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

impl From<ThemeError> for StoreError {
    fn from(value: ThemeError) -> Self {
        Self::Theme(value)
    }
}

impl From<std::io::Error> for StoreError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

fn valid_hex(value: &str, bytes: usize) -> bool {
    value.len() == bytes * 2 && value.chars().all(|c| c.is_ascii_hexdigit())
}

fn validate_entry(entry: &StoreEntry) -> Result<(), StoreError> {
    let invalid = |message: &str| StoreError::Invalid(message.to_owned());
    if entry.id.is_empty()
        || entry.id.len() > 64
        || !entry
            .id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(invalid("id"));
    }
    if entry.name.trim().is_empty() || entry.name.len() > 64 {
        return Err(invalid("name"));
    }
    if entry.description.len() > 512 || entry.author.len() > 64 || entry.version.len() > 32 {
        return Err(invalid("description/author/version"));
    }
    if let Some(package) = &entry.package {
        package.validate()?;
        if package.id != entry.id || package.mode != entry.mode {
            return Err(StoreError::IdMismatch);
        }
    }
    if !entry.download_url.is_empty()
        && !(entry.download_url.starts_with("https://")
            || entry.download_url.starts_with("http://localhost")
            || entry.download_url.starts_with("http://127.0.0.1"))
    {
        return Err(invalid("download_url"));
    }
    if entry.package.is_none() && entry.download_url.is_empty() {
        return Err(invalid("package/download_url"));
    }
    if !entry.blake3.is_empty() && !valid_hex(&entry.blake3, 32) {
        return Err(invalid("blake3"));
    }
    if !entry.signature.is_empty() && !valid_hex(&entry.signature, 64) {
        return Err(invalid("signature"));
    }
    Ok(())
}

/// Parses and validates an online catalog document. Any problem
/// rejects the whole catalog; the caller keeps the built-in one.
pub fn parse_catalog(text: &str) -> Result<Catalog, StoreError> {
    if text.len() > MAX_CATALOG_BYTES {
        return Err(StoreError::TooLarge);
    }
    let catalog: Catalog = serde_json::from_str(text)?;
    if catalog.schema != CATALOG_SCHEMA {
        return Err(StoreError::BadSchema(catalog.schema));
    }
    if catalog.themes.len() > MAX_CATALOG_ENTRIES {
        return Err(StoreError::TooLarge);
    }
    let mut ids = std::collections::BTreeSet::new();
    for entry in &catalog.themes {
        validate_entry(entry)?;
        if !ids.insert(&entry.id) {
            return Err(StoreError::Invalid("duplicate id".to_owned()));
        }
    }
    Ok(catalog)
}

/// Verifies downloaded (or catalog-embedded) package bytes against
/// the entry's hash/signature pin, then parses and validates the
/// package itself. `public_key_hex` is the publisher key; while it
/// is empty, signature-pinned packages are refused rather than
/// trusted. Hash-only pins verify without a key. Both empty is
/// refused outright for online bytes.
pub fn verify_package_bytes(
    entry: &StoreEntry,
    bytes: &[u8],
    public_key_hex: &str,
) -> Result<ThemePackage, StoreError> {
    if entry.blake3.is_empty() && entry.signature.is_empty() {
        return Err(StoreError::Unverified);
    }
    if !entry.blake3.is_empty()
        && blake3::hash(bytes).to_hex().as_str() != entry.blake3.to_ascii_lowercase()
    {
        return Err(StoreError::HashMismatch);
    }
    if !entry.signature.is_empty() {
        let mut key = [0u8; 32];
        hex::decode_to_slice(public_key_hex.trim(), &mut key).map_err(|_| StoreError::NoKey)?;
        let key = VerifyingKey::from_bytes(&key).map_err(|_| StoreError::NoKey)?;
        let mut signature = [0u8; 64];
        hex::decode_to_slice(&entry.signature, &mut signature)
            .map_err(|_| StoreError::BadSignature)?;
        key.verify_strict(bytes, &Signature::from_bytes(&signature))
            .map_err(|_| StoreError::BadSignature)?;
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| StoreError::Invalid("package is not UTF-8".to_owned()))?;
    let package = ThemePackage::from_json(text)?;
    if package.id != entry.id {
        return Err(StoreError::IdMismatch);
    }
    Ok(package)
}

/// The installed-themes folder inside the user data dir.
pub fn themes_dir(user_data_dir: &Path) -> PathBuf {
    user_data_dir.join("themes")
}

/// Installs a validated package into `dir` as `<id>.json`
/// (atomic temp+rename; reinstalling overwrites, which is how a
/// store update lands).
pub fn install(dir: &Path, package: &ThemePackage) -> Result<PathBuf, StoreError> {
    package.validate()?;
    std::fs::create_dir_all(dir)?;
    let path = dir.join(format!("{}.json", package.id));
    let tmp = dir.join(format!("{}.json.tmp", package.id));
    std::fs::write(&tmp, package.to_json())?;
    std::fs::rename(&tmp, &path)?;
    Ok(path)
}

/// Loads every valid installed theme package in `dir`, sorted by
/// name. Broken files are skipped, never fatal.
pub fn load_installed(dir: &Path) -> Vec<ThemePackage> {
    let mut packages = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return packages;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "json")
            && let Ok(text) = std::fs::read_to_string(&path)
            && let Ok(package) = ThemePackage::from_json(&text)
        {
            packages.push(package);
        }
    }
    packages.sort_by(|a, b| a.name.cmp(&b.name));
    packages
}

fn curated(description: &str, package: ThemePackage) -> StoreEntry {
    StoreEntry {
        id: package.id.clone(),
        name: package.name.clone(),
        author: "EIRVAN".to_owned(),
        description: description.to_owned(),
        version: "1.0.0".to_owned(),
        mode: package.mode,
        package: Some(package),
        download_url: String::new(),
        blake3: String::new(),
        signature: String::new(),
    }
}

/// Built-in curated store themes: extra liquid-glass palettes beyond
/// the seven picker built-ins, installable with no server. Names go
/// through i18n like the built-ins; descriptions are catalog copy
/// (content data, kept in the source language like guide entries).
pub fn builtin_catalog() -> Vec<StoreEntry> {
    vec![
        curated(
            "深紫夜幕配薰衣草高光，夜里写长文不刺眼。",
            builtin(
                "midnight-violet",
                t("午夜紫"),
                Mode::Dark,
                12.,
                18.,
                [
                    "#14101f",
                    "#1e1830",
                    "#261e3ecc",
                    "#1a1429b8",
                    "#ece7f7",
                    "#2b2342",
                    "#a79bc4",
                    "#9d7bff",
                    "#ffffff",
                    "#342757",
                    "#cdb8ff",
                    "#282040",
                    "#d5cbf0",
                    "#382e57",
                    "#ffffff2e",
                    "#00000070",
                    "#463a6b",
                    "#9d7bff99",
                    "#ff6b81",
                    "#2b0606",
                    "#4ade80",
                    "#06281a",
                    "#fbbf24",
                    "#3a2a00",
                    "#7dd3fc",
                    "#04263a",
                    "#b79cff",
                    "#9d7bff4d",
                    "#9d7bff",
                    "#a78bfa",
                    "#7dd3fc",
                    "#f472b6",
                    "#fbbf24",
                    "#4ade80",
                ],
            ),
        ),
        curated(
            "琥珀暖光洒在奶油底色上，像傍晚的台灯。",
            builtin(
                "amber-glow",
                t("琥珀暖阳"),
                Mode::Light,
                12.,
                18.,
                [
                    "#fdf6ea",
                    "#fffdf6",
                    "#fffdf6c2",
                    "#f7ead2b8",
                    "#40331c",
                    "#f3e7cf",
                    "#857050",
                    "#d97706",
                    "#fff8ec",
                    "#fbe8c8",
                    "#a35a04",
                    "#f6ecd9",
                    "#63543a",
                    "#e8d9ba",
                    "#ffffffd9",
                    "#6b53262e",
                    "#dcc9a0",
                    "#d9770680",
                    "#dc2626",
                    "#ffffff",
                    "#4d7c0f",
                    "#f7fee7",
                    "#eab308",
                    "#3a2a00",
                    "#0284c7",
                    "#ffffff",
                    "#b45309",
                    "#d9770638",
                    "#d97706",
                    "#d97706",
                    "#b45309",
                    "#65a30d",
                    "#0284c7",
                    "#db2777",
                ],
            ),
        ),
        curated(
            "石墨灰中性深色，长时间看代码和表格都稳。",
            builtin(
                "graphite",
                t("石墨"),
                Mode::Dark,
                10.,
                16.,
                [
                    "#16181c",
                    "#1f2227",
                    "#262a31cc",
                    "#1b1e24b8",
                    "#e6e8ec",
                    "#2a2e35",
                    "#9aa1ad",
                    "#8ab4f8",
                    "#0b1220",
                    "#2c3a52",
                    "#bcd3fb",
                    "#262b33",
                    "#c9ced8",
                    "#343a44",
                    "#ffffff24",
                    "#00000066",
                    "#3d434e",
                    "#8ab4f899",
                    "#f28b82",
                    "#2b0606",
                    "#81c995",
                    "#06281a",
                    "#fdd663",
                    "#3a2a00",
                    "#8ab4f8",
                    "#0b1220",
                    "#a8c7fa",
                    "#8ab4f84d",
                    "#8ab4f8",
                    "#81c995",
                    "#8ab4f8",
                    "#c58af9",
                    "#fdd663",
                    "#f28b82",
                ],
            ),
        ),
        curated(
            "海雾蓝灰，清晨海边的雾气感，柔和不抢字。",
            builtin(
                "sea-mist",
                t("海雾蓝"),
                Mode::Light,
                12.,
                18.,
                [
                    "#eef3f6",
                    "#fbfdff",
                    "#f7fbfdc2",
                    "#e0ebf1b3",
                    "#20313d",
                    "#dfeaf0",
                    "#5d7484",
                    "#2f7fa8",
                    "#ffffff",
                    "#d5e9f2",
                    "#1d5f80",
                    "#e6f0f5",
                    "#3d5566",
                    "#c6d9e4",
                    "#ffffffd9",
                    "#24404f2e",
                    "#aec9d8",
                    "#2f7fa880",
                    "#e5484d",
                    "#ffffff",
                    "#2e8b6e",
                    "#ffffff",
                    "#e8a13c",
                    "#3a2a00",
                    "#3e9be9",
                    "#ffffff",
                    "#1f6a8f",
                    "#2f7fa838",
                    "#2f7fa8",
                    "#2f9e8f",
                    "#2f7fa8",
                    "#7c8fd6",
                    "#e8a13c",
                    "#d67ba8",
                ],
            ),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer as _, SigningKey};

    #[test]
    fn builtin_catalog_is_valid_and_bundled() {
        let catalog = builtin_catalog();
        assert_eq!(catalog.len(), 4);
        for entry in &catalog {
            validate_entry(entry).unwrap();
            assert!(entry.is_bundled());
            let package = entry.package.as_ref().unwrap();
            package.validate().unwrap();
            // Store themes are extra palettes, not picker built-ins.
            assert!(crate::builtin_by_id(&entry.id).is_none());
        }
    }

    #[test]
    fn online_catalog_parses_and_rejects_bad_entries() {
        let entry = builtin_catalog().remove(0);
        let mut online = entry.clone();
        online.package = None;
        online.download_url = "https://example.com/midnight.json".to_owned();
        online.blake3 = "ab".repeat(32);
        let catalog = Catalog {
            schema: CATALOG_SCHEMA,
            themes: vec![online],
        };
        let text = serde_json::to_string(&catalog).unwrap();
        assert_eq!(parse_catalog(&text).unwrap(), catalog);

        // Plain-http download, missing pin fields, dup ids, bad schema.
        let mut bad = catalog.clone();
        bad.themes[0].download_url = "http://example.com/x.json".to_owned();
        assert!(parse_catalog(&serde_json::to_string(&bad).unwrap()).is_err());
        let mut bad = catalog.clone();
        bad.themes.push(bad.themes[0].clone());
        assert!(parse_catalog(&serde_json::to_string(&bad).unwrap()).is_err());
        let mut bad = catalog;
        bad.schema = 99;
        assert!(matches!(
            parse_catalog(&serde_json::to_string(&bad).unwrap()),
            Err(StoreError::BadSchema(99))
        ));
    }

    #[test]
    fn package_bytes_need_a_valid_hash_or_signature() {
        let entry = builtin_catalog().remove(0);
        let package = entry.package.clone().unwrap();
        let bytes = package.to_json().into_bytes();

        // Neither pin: refused even though the package is fine.
        let mut online = entry.clone();
        online.package = None;
        assert!(matches!(
            verify_package_bytes(&online, &bytes, ""),
            Err(StoreError::Unverified)
        ));

        // Hash pin: right hash installs, wrong hash refuses.
        online.blake3 = blake3::hash(&bytes).to_hex().to_string();
        assert_eq!(
            verify_package_bytes(&online, &bytes, "").unwrap().id,
            package.id
        );
        online.blake3 = "00".repeat(32);
        assert!(matches!(
            verify_package_bytes(&online, &bytes, ""),
            Err(StoreError::HashMismatch)
        ));

        // Signature pin: needs the publisher key; tampering refuses.
        let key = SigningKey::from_bytes(&[7u8; 32]);
        online.blake3 = String::new();
        online.signature = hex::encode(key.sign(&bytes).to_bytes());
        let public = hex::encode(key.verifying_key().to_bytes());
        assert!(verify_package_bytes(&online, &bytes, &public).is_ok());
        assert!(matches!(
            verify_package_bytes(&online, &bytes, ""),
            Err(StoreError::NoKey)
        ));
        let mut tampered = bytes.clone();
        tampered.push(b' ');
        assert!(matches!(
            verify_package_bytes(&online, &tampered, &public),
            Err(StoreError::BadSignature)
        ));
    }

    #[test]
    fn install_and_load_installed_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let themes = themes_dir(dir.path());
        assert!(load_installed(&themes).is_empty());
        let entry = builtin_catalog().remove(1);
        let package = entry.package.unwrap();
        install(&themes, &package).unwrap();
        // Reinstall overwrites (store update path).
        install(&themes, &package).unwrap();
        std::fs::write(themes.join("broken.json"), "{nope").unwrap();
        let loaded = load_installed(&themes);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, package.id);
    }
}
