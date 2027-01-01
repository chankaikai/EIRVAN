//! Plugin store: a browsable catalog of declarative plugins.
//!
//! Same shape as the theme store, same trust rules: the built-in
//! curated catalog ([`builtin_catalog`]) ships in the binary and
//! installs with no server; an online catalog ([`Catalog`], fetched
//! from [`CATALOG_URLS`] or the signed manifest's
//! `plugin_store_url`) lists entries whose `plugin.json` bytes must
//! match the catalog's blake3 hash and/or Ed25519 publisher
//! signature before install ([`verify_package_bytes`]). Online
//! packages are bare `plugin.json` manifests — declarative data
//! only, exactly like a local import; zip packages stay a local
//! import path.
//!
//! Installing never enables a plugin and never grants a permission:
//! the installed plugin lands disabled with zero grants, and the
//! user opts in item by item in settings, same as an import. The
//! store listing shows the full permission ask up front so the
//! decision starts before the install click.

use std::path::Path;

use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};

use crate::{
    Action, CommandContribution, Contributions, Manifest, PanelContribution, Permission, Plugin,
    PluginError, PluginState, SCHEMA, example_manifest, invalid,
};

/// Online catalog schema version.
pub const CATALOG_SCHEMA: u32 = 1;
pub const MAX_CATALOG_BYTES: usize = 1024 * 1024;
pub const MAX_CATALOG_ENTRIES: usize = 200;

/// Where the online plugin catalog is fetched from when the signed
/// update manifest does not override it (`plugin_store_url`).
/// Domestic mirror first. The file does not exist yet — fetching
/// fails soft and the built-in catalog stays browsable.
pub const CATALOG_URLS: [&str; 2] = [
    "https://gitee.com/lu-chen-0213/eirvan/raw/main/release/plugin-store.json",
    "https://raw.githubusercontent.com/chankaikai/EIRVAN/main/release/plugin-store.json",
];

/// One store listing. `manifest` is set for built-in entries (and
/// may be set online); otherwise `download_url` points at the
/// `plugin.json` and `blake3`/`signature` pin its bytes.
/// `permissions` mirrors the manifest's ask so the listing can show
/// it before any download.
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
    #[serde(default)]
    pub permissions: Vec<Permission>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<Manifest>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub download_url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub blake3: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub signature: String,
}

impl StoreEntry {
    pub fn is_bundled(&self) -> bool {
        self.manifest.is_some()
    }
}

/// The online catalog document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Catalog {
    pub schema: u32,
    #[serde(default)]
    pub plugins: Vec<StoreEntry>,
}

fn valid_hex(value: &str, bytes: usize) -> bool {
    value.len() == bytes * 2 && value.chars().all(|c| c.is_ascii_hexdigit())
}

fn validate_entry(entry: &StoreEntry) -> Result<(), PluginError> {
    if entry.name.trim().is_empty() || entry.name.len() > 80 {
        return Err(invalid("商店条目名称无效"));
    }
    if entry.description.len() > 512 || entry.author.len() > 64 || entry.version.len() > 32 {
        return Err(invalid("商店条目描述过长"));
    }
    if let Some(manifest) = &entry.manifest {
        manifest.validate()?;
        if manifest.id != entry.id {
            return Err(invalid("插件清单 id 与目录条目不一致"));
        }
        // The listing must show the real ask, not a smaller one.
        let mut listed = entry.permissions.clone();
        let mut asked = manifest.permissions.clone();
        listed.sort();
        asked.sort();
        if listed != asked {
            return Err(invalid("商店条目权限与插件清单不一致"));
        }
    }
    if !entry.download_url.is_empty()
        && !(entry.download_url.starts_with("https://")
            || entry.download_url.starts_with("http://localhost")
            || entry.download_url.starts_with("http://127.0.0.1"))
    {
        return Err(invalid("商店条目下载地址必须是 https"));
    }
    if entry.manifest.is_none() && entry.download_url.is_empty() {
        return Err(invalid("商店条目缺少插件清单和下载地址"));
    }
    if !entry.blake3.is_empty() && !valid_hex(&entry.blake3, 32) {
        return Err(invalid("商店条目哈希格式不对"));
    }
    if !entry.signature.is_empty() && !valid_hex(&entry.signature, 64) {
        return Err(invalid("商店条目签名格式不对"));
    }
    Ok(())
}

/// Parses and validates an online catalog document. Any problem
/// rejects the whole catalog; the caller keeps the built-in one.
pub fn parse_catalog(text: &str) -> Result<Catalog, PluginError> {
    if text.len() > MAX_CATALOG_BYTES {
        return Err(invalid("商店目录太大"));
    }
    let catalog: Catalog = serde_json::from_str(text)?;
    if catalog.schema != CATALOG_SCHEMA {
        return Err(invalid("不支持的商店目录版本"));
    }
    if catalog.plugins.len() > MAX_CATALOG_ENTRIES {
        return Err(invalid("商店目录条目过多"));
    }
    let mut ids = std::collections::BTreeSet::new();
    for entry in &catalog.plugins {
        validate_entry(entry)?;
        if !ids.insert(&entry.id) {
            return Err(invalid("商店目录有重复的插件 id"));
        }
    }
    Ok(catalog)
}

/// Verifies downloaded `plugin.json` bytes against the entry's
/// hash/signature pin, then parses and validates the manifest.
/// `public_key_hex` is the publisher key; while empty,
/// signature-pinned packages are refused rather than trusted.
/// Both pins empty is refused outright for online bytes.
pub fn verify_package_bytes(
    entry: &StoreEntry,
    bytes: &[u8],
    public_key_hex: &str,
) -> Result<Manifest, PluginError> {
    if entry.blake3.is_empty() && entry.signature.is_empty() {
        return Err(invalid("在线插件包缺少哈希和签名，已拒绝安装"));
    }
    if !entry.blake3.is_empty()
        && blake3::hash(bytes).to_hex().as_str() != entry.blake3.to_ascii_lowercase()
    {
        return Err(invalid("插件包校验失败：哈希不一致，已拒绝安装"));
    }
    if !entry.signature.is_empty() {
        let mut key = [0u8; 32];
        hex::decode_to_slice(public_key_hex.trim(), &mut key)
            .map_err(|_| invalid("尚未配置发布者公钥，无法校验签名插件包，已拒绝安装"))?;
        let key = VerifyingKey::from_bytes(&key)
            .map_err(|_| invalid("尚未配置发布者公钥，无法校验签名插件包，已拒绝安装"))?;
        let mut signature = [0u8; 64];
        hex::decode_to_slice(&entry.signature, &mut signature)
            .map_err(|_| invalid("插件包校验失败：签名无效，已拒绝安装"))?;
        key.verify_strict(bytes, &Signature::from_bytes(&signature))
            .map_err(|_| invalid("插件包校验失败：签名无效，已拒绝安装"))?;
    }
    let text = std::str::from_utf8(bytes).map_err(|_| invalid("插件清单不是 UTF-8 文本"))?;
    let manifest = Manifest::parse(text)?;
    if manifest.id != entry.id {
        return Err(invalid("插件清单 id 与目录条目不一致，已拒绝安装"));
    }
    Ok(manifest)
}

/// Installs a validated manifest into the plugins dir. The plugin
/// lands disabled with no permissions granted — installing is not
/// consent. Reinstalling the same id is refused (delete the old
/// one first), so a store update can never silently widen grants.
pub fn install_manifest(dir: &Path, manifest: &Manifest) -> Result<Plugin, PluginError> {
    manifest.validate()?;
    let target = dir.join(&manifest.id);
    if target.exists() {
        return Err(invalid("同 id 插件已存在，先删除旧的再安装"));
    }
    std::fs::create_dir_all(&target)?;
    let result = std::fs::write(
        target.join(crate::MANIFEST_NAME),
        serde_json::to_string_pretty(manifest)?,
    );
    if let Err(error) = result {
        let _ = std::fs::remove_dir_all(&target);
        return Err(error.into());
    }
    Ok(Plugin {
        manifest: manifest.clone(),
        dir: target,
        state: PluginState::default(),
    })
}

fn curated(manifest: Manifest) -> StoreEntry {
    StoreEntry {
        id: manifest.id.clone(),
        name: manifest.name.clone(),
        author: manifest.author.clone(),
        description: manifest.description.clone(),
        version: manifest.version.clone(),
        permissions: manifest.permissions.clone(),
        manifest: Some(manifest),
        download_url: String::new(),
        blake3: String::new(),
        signature: String::new(),
    }
}

fn command(id: &str, title: &str, keywords: &str, action: Action) -> CommandContribution {
    CommandContribution {
        id: id.to_owned(),
        title: title.to_owned(),
        keywords: keywords.to_owned(),
        action,
    }
}

/// Built-in curated store plugins: the example word-tools plus
/// meeting/diary templates and text cleanup — all declarative,
/// installable with no server.
pub fn builtin_catalog() -> Vec<StoreEntry> {
    vec![
        curated(example_manifest()),
        curated(Manifest {
            schema: SCHEMA,
            id: "eirvan.meeting-notes".to_owned(),
            name: "会议纪要模板".to_owned(),
            version: "1.0.0".to_owned(),
            author: "EIRVAN".to_owned(),
            description: "一键在文末插入会议纪要骨架：议题、结论、待办与负责人。".to_owned(),
            permissions: vec![Permission::ModifyDocument, Permission::Commands],
            contributes: Contributions {
                commands: vec![command(
                    "insert-meeting",
                    "插入会议纪要模板",
                    "meeting 会议 纪要 模板",
                    Action::InsertTemplate {
                        text: "\n\n## 会议纪要 {{date}}\n\n### 议题\n\n- \n\n### 结论\n\n- \n\n### 待办\n\n- [ ] 事项（负责人：，截止：）\n".to_owned(),
                    },
                )],
                panels: vec![],
            },
        }),
        curated(Manifest {
            schema: SCHEMA,
            id: "eirvan.diary".to_owned(),
            name: "日记模板".to_owned(),
            version: "1.0.0".to_owned(),
            author: "EIRVAN".to_owned(),
            description: "一键插入带日期的日记骨架：今天做了什么、想到了什么、明天计划。".to_owned(),
            permissions: vec![Permission::ModifyDocument, Permission::Commands, Permission::Panels],
            contributes: Contributions {
                commands: vec![command(
                    "insert-diary",
                    "插入今日日记模板",
                    "diary 日记 模板 日期",
                    Action::InsertTemplate {
                        text: "\n\n## {{date}}\n\n### 今天做了什么\n\n\n### 想到了什么\n\n\n### 明天计划\n\n- [ ] \n".to_owned(),
                    },
                )],
                panels: vec![PanelContribution {
                    id: "diary".to_owned(),
                    title: "日记".to_owned(),
                    lines: vec![
                        "点下面的按钮，在当前文档末尾插入今天的日记骨架。".to_owned(),
                        "日期由宿主填入，插件不执行代码。".to_owned(),
                    ],
                }],
            },
        }),
        curated(Manifest {
            schema: SCHEMA,
            id: "eirvan.text-cleanup".to_owned(),
            name: "文本清理".to_owned(),
            version: "1.0.0".to_owned(),
            author: "EIRVAN".to_owned(),
            description: "全文替换清理：全角空格转半角、中文引号转直引号。执行前会报替换处数。".to_owned(),
            permissions: vec![Permission::ModifyDocument, Permission::Commands],
            contributes: Contributions {
                commands: vec![
                    command(
                        "fullwidth-space",
                        "全角空格转半角",
                        "cleanup 清理 全角 空格",
                        Action::ReplaceAll {
                            find: "\u{3000}".to_owned(),
                            replace: " ".to_owned(),
                        },
                    ),
                    command(
                        "curly-quotes",
                        "中文引号转直引号",
                        "cleanup 清理 引号",
                        Action::ReplaceAll {
                            find: "“".to_owned(),
                            replace: "\"".to_owned(),
                        },
                    ),
                ],
                panels: vec![],
            },
        }),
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
            entry.manifest.as_ref().unwrap().validate().unwrap();
        }
    }

    #[test]
    fn online_catalog_parses_and_rejects_bad_entries() {
        let mut online = builtin_catalog().remove(1);
        online.manifest = None;
        online.download_url = "https://example.com/plugin.json".to_owned();
        online.blake3 = "cd".repeat(32);
        let catalog = Catalog {
            schema: CATALOG_SCHEMA,
            plugins: vec![online],
        };
        let text = serde_json::to_string(&catalog).unwrap();
        assert_eq!(parse_catalog(&text).unwrap(), catalog);

        // A listing that understates the permission ask is refused.
        let mut lying = builtin_catalog().remove(0);
        lying.permissions.retain(|p| *p != Permission::ExportFile);
        let catalog = Catalog {
            schema: CATALOG_SCHEMA,
            plugins: vec![lying],
        };
        assert!(parse_catalog(&serde_json::to_string(&catalog).unwrap()).is_err());
    }

    #[test]
    fn package_bytes_need_a_valid_hash_or_signature() {
        let entry = builtin_catalog().remove(1);
        let manifest = entry.manifest.clone().unwrap();
        let bytes = serde_json::to_string(&manifest).unwrap().into_bytes();

        let mut online = entry.clone();
        online.manifest = None;
        assert!(verify_package_bytes(&online, &bytes, "").is_err());

        online.blake3 = blake3::hash(&bytes).to_hex().to_string();
        assert_eq!(
            verify_package_bytes(&online, &bytes, "").unwrap().id,
            manifest.id
        );
        online.blake3 = "00".repeat(32);
        assert!(verify_package_bytes(&online, &bytes, "").is_err());

        let key = SigningKey::from_bytes(&[9u8; 32]);
        online.blake3 = String::new();
        online.signature = hex::encode(key.sign(&bytes).to_bytes());
        let public = hex::encode(key.verifying_key().to_bytes());
        assert!(verify_package_bytes(&online, &bytes, &public).is_ok());
        assert!(verify_package_bytes(&online, &bytes, "").is_err());
        let mut tampered = bytes.clone();
        tampered.push(b' ');
        assert!(verify_package_bytes(&online, &tampered, &public).is_err());
    }

    #[test]
    fn install_lands_disabled_with_no_grants() {
        let dir = tempfile::tempdir().unwrap();
        let plugins_dir = dir.path().join("plugins");
        let manifest = builtin_catalog().remove(2).manifest.unwrap();
        let plugin = install_manifest(&plugins_dir, &manifest).unwrap();
        assert!(!plugin.state.enabled);
        assert!(plugin.state.granted.is_empty());
        // Reinstall refused; grants can never widen silently.
        assert!(install_manifest(&plugins_dir, &manifest).is_err());
        let (loaded, errors) = crate::load_plugins(&plugins_dir);
        assert!(errors.is_empty());
        assert_eq!(loaded.len(), 1);
    }
}
