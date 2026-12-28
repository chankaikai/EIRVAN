//! B1 第三步：需转换项转换落位。
//!
//! 在导入落位（无损项进 Documents/、其余原样归档）之后，把能确认
//! 格式的需转换项真正转换进 EIRVAN 数据结构，原归档始终保留：
//! - `.inkwell/notes.json` 页边便条、`refs.json` 参考资料：按原格式
//!   解析（明文 JSON，或 `FWENC1` AES-256-GCM 加密旁档，密钥为源
//!   数据根的 `sidecar.key`），落到 `.eirvan/legacy-converted/`
//!   转换清单，UI/CLI 可查看；解密/解析失败显式报告，不丢数据。
//! - `history/<路径键>/` 快照：按 name.txt 映射到已导入文档，复制到
//!   时光机目录（对象 ID 键），可在时光机列出/恢复；同名歧义、
//!   时间戳冲突、超过保留上限都显式报告，绝不覆盖/静默丢版。
//! - 设置/主题 JSON：能确认的键逐键映射到 `.eirvan/settings/`，
//!   无落点键登记保全（只记键名，敏感值不抄录）并报告；无法确认
//!   形态的文件只归档并报告，不编造格式。
//! 每批转换写一份清单 JSON（创建文件+哈希、备份、映射结果），
//! 撤销导入时按清单回滚；重复导入同源同哈希跳过（幂等）。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use aes_gcm::aead::{AeadInPlace, KeyInit};
use serde::{Deserialize, Serialize};

use crate::legacy_import::{
    join_rel, now_secs, sha256_bytes, sha256_file, unique_stamp_dir, LegacyImportAction,
    LegacyImportEntry, LegacyItem, LegacyKind, LegacyScanReport, LegacyTier,
};

/// 转换后的页边便条（字段与原 Note 一致，另记所属文档）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConvertedNote {
    /// 所属文档（导入后相对路径；未映射到文档时为原文件名）。
    pub document: String,
    pub document_id: Option<String>,
    pub id: String,
    pub quote: String,
    pub text: String,
    pub ts: i64,
    pub done: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occ: Option<u64>,
}

/// 转换后的参考资料（字段与原 Ref 一致）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConvertedRef {
    pub document: String,
    pub document_id: Option<String>,
    pub id: String,
    pub title: String,
    pub source: String,
    pub body: String,
    pub ts: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreatedFile {
    pub path: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupFile {
    pub path: String,
    pub backup: String,
}

/// 一批转换的清单（落盘 `.eirvan/legacy-converted/<stamp>.json`）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConversionManifest {
    pub version: u32,
    pub source_relative_path: String,
    pub source_sha256: String,
    pub kind: String,
    #[serde(default)]
    pub notes: Vec<ConvertedNote>,
    #[serde(default)]
    pub refs: Vec<ConvertedRef>,
    #[serde(default)]
    pub created_files: Vec<CreatedFile>,
    #[serde(default)]
    pub backups: Vec<BackupFile>,
    #[serde(default)]
    pub settings_mapped: Vec<String>,
    #[serde(default)]
    pub settings_unmapped: Vec<String>,
    pub note: String,
}

/// 已导入文档的映射信息（对象 ID、相对路径、显示名）。
pub struct DocRef {
    pub id: String,
    pub relative_path: String,
    pub display_name: String,
}

fn converted_dir(target_root: &Path) -> PathBuf {
    target_root.join(".eirvan/legacy-converted")
}

fn load_manifests(target_root: &Path) -> Vec<ConversionManifest> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(converted_dir(target_root)) {
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            if path.extension().and_then(|e| e.to_str()) == Some("json") {
                if let Ok(raw) = fs::read(&path) {
                    if let Ok(m) = serde_json::from_slice::<ConversionManifest>(&raw) {
                        out.push(m);
                    }
                }
            }
        }
    }
    out
}

/// 全部已转换页边便条（UI/CLI 查看）。
pub fn converted_notes(target_root: &Path) -> Vec<ConvertedNote> {
    load_manifests(target_root)
        .into_iter()
        .flat_map(|m| m.notes)
        .collect()
}

/// 全部已转换参考资料。
pub fn converted_refs(target_root: &Path) -> Vec<ConvertedRef> {
    load_manifests(target_root)
        .into_iter()
        .flat_map(|m| m.refs)
        .collect()
}

fn already_converted(target_root: &Path, item: &LegacyItem) -> bool {
    load_manifests(target_root)
        .iter()
        .any(|m| m.source_relative_path == item.relative_path && m.source_sha256 == item.sha256)
}

fn write_manifest(
    target_root: &Path,
    manifest: &ConversionManifest,
) -> std::io::Result<(String, String)> {
    let dir = converted_dir(target_root);
    fs::create_dir_all(&dir)?;
    let stamp = now_secs();
    let mut path = dir.join(format!("{stamp}.json"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{stamp}-{n}.json"));
        n += 1;
    }
    let json = serde_json::to_vec_pretty(manifest).expect("manifest serializes");
    fs::write(&path, &json)?;
    let rel = format!(
        ".eirvan/legacy-converted/{}",
        path.file_name().unwrap_or_default().to_string_lossy()
    );
    Ok((rel, sha256_bytes(&json)))
}

fn entry(
    item: &LegacyItem,
    action: LegacyImportAction,
    destination: Option<String>,
    note: String,
) -> LegacyImportEntry {
    LegacyImportEntry {
        relative_path: item.relative_path.clone(),
        kind: item.kind,
        tier: item.tier,
        action,
        destination,
        backup: None,
        sha256: item.sha256.clone(),
        note,
    }
}

/// 解密旁档文本：明文原样返回；`FWENC1\n` + base64(iv|tag|密文)
/// 用源数据根 sidecar.key（base64 的 32 字节）AES-256-GCM 解密。
fn decrypt_sidecar(text: &str, scan: &LegacyScanReport) -> Result<String, String> {
    let Some(b64) = text.strip_prefix("FWENC1\n") else {
        return Ok(text.to_string());
    };
    let key_item = scan
        .items
        .iter()
        .find(|i| i.relative_path == "sidecar.key" || i.relative_path.ends_with("/sidecar.key"));
    let Some(key_item) = key_item else {
        return Err(
            "加密旁档（FWENC1）但源目录无 sidecar.key，无法解密；原归档保留，补齐密钥后可重导入转换"
                .into(),
        );
    };
    let key_text = fs::read_to_string(join_rel(&scan.root, &key_item.relative_path))
        .map_err(|e| format!("sidecar.key 读取失败：{e}"))?;
    let key_bytes = flowriter_core::base64::decode(key_text.trim())
        .ok_or("sidecar.key 不是合法 base64，无法解密；原归档保留")?;
    let key: [u8; 32] = key_bytes
        .as_slice()
        .try_into()
        .map_err(|_| "sidecar.key 长度不是 32 字节，无法解密；原归档保留".to_string())?;
    let raw = flowriter_core::base64::decode(b64.trim())
        .ok_or("加密旁档 base64 损坏，无法解密；原归档保留")?;
    if raw.len() < 28 {
        return Err("加密旁档长度不足（iv+tag），无法解密；原归档保留".into());
    }
    let (iv, rest) = raw.split_at(12);
    let (tag, ct) = rest.split_at(16);
    let cipher = aes_gcm::Aes256Gcm::new_from_slice(&key).expect("32 byte key");
    let mut buf = ct.to_vec();
    cipher
        .decrypt_in_place_detached(
            aes_gcm::aead::generic_array::GenericArray::from_slice(iv),
            b"",
            &mut buf,
            aes_gcm::aead::generic_array::GenericArray::from_slice(tag),
        )
        .map_err(|_| "加密旁档解密失败（密钥不符或数据损坏）；原归档保留".to_string())?;
    String::from_utf8(buf).map_err(|_| "旁档解密后不是 UTF-8 文本；原归档保留".into())
}

/// 按文件名找已导入文档：优先同目录，其次唯一同名；歧义返回 None。
fn map_document(docs: &[DocRef], sidecar_rel: &str, file_name: &str) -> Option<(String, String)> {
    // sidecar 所在文档目录：.inkwell 的父目录，或 Bundle 的 resource 上级
    let parts: Vec<&str> = sidecar_rel.split('/').collect();
    let doc_dir: Vec<&str> = if parts.len() >= 2 && parts[parts.len() - 2] == ".inkwell" {
        parts[..parts.len() - 2].to_vec()
    } else if parts.len() >= 3 && parts[parts.len() - 3] == "resource" {
        parts[..parts.len() - 3].to_vec()
    } else {
        Vec::new()
    };
    let expected = if doc_dir.is_empty() {
        format!("Documents/{file_name}")
    } else {
        format!("Documents/{}/{file_name}", doc_dir.join("/"))
    };
    if let Some(d) = docs.iter().find(|d| d.relative_path == expected) {
        return Some((d.relative_path.clone(), d.id.clone()));
    }
    let same_name: Vec<&DocRef> = docs
        .iter()
        .filter(|d| d.relative_path.rsplit('/').next() == Some(file_name))
        .collect();
    if same_name.len() == 1 {
        return Some((same_name[0].relative_path.clone(), same_name[0].id.clone()));
    }
    None
}

fn convert_sidecar(
    scan: &LegacyScanReport,
    target_root: &Path,
    docs: &[DocRef],
    item: &LegacyItem,
    is_notes: bool,
) -> LegacyImportEntry {
    let label = if is_notes {
        "页边便条"
    } else {
        "参考资料"
    };
    let fail = |note: String| {
        entry(
            item,
            LegacyImportAction::ConversionFailed,
            None,
            format!("{label}转换失败：{note}"),
        )
    };
    let raw = match fs::read_to_string(join_rel(&scan.root, &item.relative_path)) {
        Ok(t) => t,
        Err(e) => return fail(format!("读取失败 {e}；原归档保留")),
    };
    let plain = match decrypt_sidecar(&raw, scan) {
        Ok(t) => t,
        Err(e) => return fail(e),
    };
    let parsed: serde_json::Value = match serde_json::from_str(&plain) {
        Ok(v) => v,
        Err(e) => return fail(format!("JSON 解析失败 {e}；原归档保留")),
    };
    let Some(files) = parsed.get("files").and_then(|f| f.as_object()) else {
        return fail("格式不是 {version,files:{文件名:[...]}}，无法确认形态；只归档不编造".into());
    };
    let mut notes = Vec::new();
    let mut refs = Vec::new();
    let mut invalid = 0usize;
    let mut unmapped_docs: Vec<String> = Vec::new();
    for (file_name, list) in files {
        let Some(list) = list.as_array() else {
            invalid += 1;
            continue;
        };
        let mapped = map_document(docs, &item.relative_path, file_name);
        if mapped.is_none() && !list.is_empty() {
            unmapped_docs.push(file_name.clone());
        }
        let (document, document_id) = match mapped {
            Some((rel, id)) => (rel, Some(id)),
            None => (file_name.clone(), None),
        };
        for v in list {
            let id = v.get("id").and_then(|x| x.as_str());
            if is_notes {
                let text = v.get("text").and_then(|x| x.as_str());
                match (id, text) {
                    (Some(id), Some(text)) => notes.push(ConvertedNote {
                        document: document.clone(),
                        document_id: document_id.clone(),
                        id: id.to_string(),
                        quote: v
                            .get("quote")
                            .and_then(|x| x.as_str())
                            .unwrap_or_default()
                            .to_string(),
                        text: text.to_string(),
                        ts: v.get("ts").and_then(|x| x.as_i64()).unwrap_or(0),
                        done: v.get("done").and_then(|x| x.as_bool()).unwrap_or(false),
                        occ: v.get("occ").and_then(|x| x.as_u64()).filter(|o| *o > 0),
                    }),
                    _ => invalid += 1,
                }
            } else {
                let body = v.get("body").and_then(|x| x.as_str());
                match (id, body) {
                    (Some(id), Some(body)) => refs.push(ConvertedRef {
                        document: document.clone(),
                        document_id: document_id.clone(),
                        id: id.to_string(),
                        title: v
                            .get("title")
                            .and_then(|x| x.as_str())
                            .unwrap_or_default()
                            .to_string(),
                        source: v
                            .get("source")
                            .and_then(|x| x.as_str())
                            .unwrap_or_default()
                            .to_string(),
                        body: body.to_string(),
                        ts: v.get("ts").and_then(|x| x.as_i64()).unwrap_or(0),
                    }),
                    _ => invalid += 1,
                }
            }
        }
    }
    let count = if is_notes { notes.len() } else { refs.len() };
    let mut note = format!("{label}转换 {count} 条，原归档保留");
    if invalid > 0 {
        note.push_str(&format!("；{invalid} 条记录字段不完整未转换（原归档保留）"));
    }
    if !unmapped_docs.is_empty() {
        note.push_str(&format!(
            "；未映射到已导入文档的文件：{}（便条/参考仍已转换保存）",
            unmapped_docs.join("、")
        ));
    }
    let manifest = ConversionManifest {
        version: 1,
        source_relative_path: item.relative_path.clone(),
        source_sha256: item.sha256.clone(),
        kind: if is_notes {
            "notes".into()
        } else {
            "refs".into()
        },
        notes,
        refs,
        created_files: Vec::new(),
        backups: Vec::new(),
        settings_mapped: Vec::new(),
        settings_unmapped: Vec::new(),
        note: note.clone(),
    };
    match write_manifest(target_root, &manifest) {
        Ok((rel, _)) => entry(item, LegacyImportAction::Converted, Some(rel), note),
        Err(e) => fail(format!("转换清单写入失败 {e}；原归档保留")),
    }
}

fn convert_history(
    scan: &LegacyScanReport,
    target_root: &Path,
    docs: &[DocRef],
    key: &str,
    items: &[&LegacyItem],
) -> LegacyImportEntry {
    let head = items[0];
    let mut synthetic = head.clone();
    synthetic.relative_path = format!("history/{key}");
    synthetic.sha256 = sha256_bytes(
        items
            .iter()
            .map(|i| i.sha256.as_str())
            .collect::<Vec<_>>()
            .join(":")
            .as_bytes(),
    );
    let fail = |note: String| entry(&synthetic, LegacyImportAction::ConversionFailed, None, note);
    if already_converted(target_root, &synthetic) {
        return entry(
            &synthetic,
            LegacyImportAction::SkippedIdentical,
            None,
            "历史快照已转换（幂等跳过）".into(),
        );
    }
    // name.txt 记录原文档文件名，靠它映射到已导入文档
    let name_item = items
        .iter()
        .find(|i| i.relative_path.ends_with("/name.txt"));
    let Some(name_item) = name_item else {
        return fail(format!(
            "history/{key} 无 name.txt，无法确认所属文档；快照原归档保留，未静默丢版"
        ));
    };
    let doc_name = fs::read_to_string(join_rel(&scan.root, &name_item.relative_path))
        .unwrap_or_default()
        .trim()
        .to_string();
    let matches: Vec<&DocRef> = docs
        .iter()
        .filter(|d| d.relative_path.rsplit('/').next() == Some(doc_name.as_str()))
        .collect();
    let doc = match matches.len() {
        1 => matches[0],
        0 => {
            return fail(format!(
                "history/{key} 的文档「{doc_name}」未在已导入文档中找到；快照原归档保留，未静默丢版"
            ))
        }
        n => {
            return fail(format!(
                "history/{key} 的文档「{doc_name}」有 {n} 篇同名，无法确认映射；快照原归档保留，未静默丢版"
            ))
        }
    };
    let dest_dir_rel = format!(
        ".eirvan/history/{}",
        flowriter_core::History::key_of(&doc.id)
    );
    let dest_dir = join_rel(target_root, &dest_dir_rel);
    if let Err(e) = fs::create_dir_all(&dest_dir) {
        return fail(format!("时光机目录创建失败 {e}；快照原归档保留"));
    }
    let mut created = Vec::new();
    let mut conflicts = 0usize;
    let mut skipped = 0usize;
    let mut snapshots = 0usize;
    for item in items {
        let file_name = item.relative_path.rsplit('/').next().unwrap_or_default();
        let is_snapshot = file_name.ends_with(".md")
            && file_name
                .trim_end_matches(".md")
                .bytes()
                .all(|b| b.is_ascii_digit());
        let is_tag = file_name.ends_with(".tag");
        if !is_snapshot && !is_tag && file_name != "dismissed.json" {
            continue;
        }
        if is_snapshot {
            snapshots += 1;
        }
        let dest = dest_dir.join(file_name);
        let dest_rel = format!("{dest_dir_rel}/{file_name}");
        if dest.is_file() {
            if sha256_file(&dest).unwrap_or_default() == item.sha256 {
                skipped += 1;
            } else if file_name == "dismissed.json" {
                // dismissed 合并并集，不覆盖丢失
                let old: Vec<String> = fs::read_to_string(&dest)
                    .ok()
                    .and_then(|t| serde_json::from_str(&t).ok())
                    .unwrap_or_default();
                let new: Vec<String> =
                    fs::read_to_string(join_rel(&scan.root, &item.relative_path))
                        .ok()
                        .and_then(|t| serde_json::from_str(&t).ok())
                        .unwrap_or_default();
                let mut merged = old;
                for k in new {
                    if !merged.contains(&k) {
                        merged.push(k);
                    }
                }
                if let Ok(json) = serde_json::to_vec(&merged) {
                    let _ = fs::write(&dest, &json);
                    created.push(CreatedFile {
                        path: dest_rel,
                        sha256: sha256_bytes(&json),
                    });
                }
            } else {
                conflicts += 1;
            }
            continue;
        }
        match fs::copy(join_rel(&scan.root, &item.relative_path), &dest) {
            Ok(_) => created.push(CreatedFile {
                path: dest_rel,
                sha256: item.sha256.clone(),
            }),
            Err(_) => conflicts += 1,
        }
    }
    // name.txt 写导入后文档名，时光机列表可读
    let _ = fs::write(dest_dir.join("name.txt"), &doc_name);
    let mut note = format!(
        "历史快照映射到「{}」：导入 {} 个文件（快照 {snapshots} 份），可在时光机列出/恢复；原归档保留",
        doc.display_name,
        created.len()
    );
    if skipped > 0 {
        note.push_str(&format!("；{skipped} 个已存在且一致跳过"));
    }
    if conflicts > 0 {
        note.push_str(&format!(
            "；{conflicts} 个时间戳冲突未覆盖（原归档保留，未静默丢版）"
        ));
    }
    if snapshots > flowriter_core::history::HIST_KEEP {
        note.push_str(&format!(
            "；快照数 {snapshots} 超过时光机保留上限 {}，已全部导入并报告，后续保存可能按原规则清理非里程碑版",
            flowriter_core::history::HIST_KEEP
        ));
    }
    let manifest = ConversionManifest {
        version: 1,
        source_relative_path: synthetic.relative_path.clone(),
        source_sha256: synthetic.sha256.clone(),
        kind: "history".into(),
        notes: Vec::new(),
        refs: Vec::new(),
        created_files: created,
        backups: Vec::new(),
        settings_mapped: Vec::new(),
        settings_unmapped: Vec::new(),
        note: note.clone(),
    };
    match write_manifest(target_root, &manifest) {
        Ok((rel, _)) => entry(&synthetic, LegacyImportAction::Converted, Some(rel), note),
        Err(e) => fail(format!("转换清单写入失败 {e}；快照原归档保留")),
    }
}

const DARK_THEMES: &[&str] = &[
    "dark",
    "midnight",
    "graphite",
    "nord",
    "dusk",
    "pine",
    "dracula",
    "solarized-dark",
    "gruvbox",
    "tokyo",
    "mocha",
    "onedark",
    "monokai",
    "terminal",
    "amber",
    "ink",
    "obsidian",
    "ember",
    "aurora",
    "deep-sea",
    "plum",
    "cocoa",
    "slate",
    "neon",
    "carbon",
];
const LIGHT_THEMES: &[&str] = &[
    "light",
    "word",
    "sepia",
    "ocean",
    "forest",
    "lavender",
    "rose",
    "solarized",
    "gruvbox-light",
    "latte",
    "cloud",
    "mint",
    "peach",
    "sky",
    "sand",
    "lilac-mist",
    "lemon",
    "coral",
    "porcelain",
    "matcha",
];
/// 敏感键：只登记键名，不抄录值。
const SENSITIVE_KEYS: &[&str] = &["aiKeys", "aiBaseUrls"];

fn convert_settings(
    scan: &LegacyScanReport,
    target_root: &Path,
    item: &LegacyItem,
) -> LegacyImportEntry {
    let fail = |note: String| entry(item, LegacyImportAction::ConversionFailed, None, note);
    let raw = match fs::read_to_string(join_rel(&scan.root, &item.relative_path)) {
        Ok(t) => t,
        Err(e) => return fail(format!("设置文件读取失败 {e}；原归档保留")),
    };
    let parsed: serde_json::Value = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(e) => return fail(format!("设置 JSON 解析失败 {e}；原归档保留")),
    };
    // 形态确认：直接设置对象，或 localStorage 导出 {inkwell.settings.v1: {...}|"json"}
    let settings_obj = if let Some(inner) = parsed.get("inkwell.settings.v1") {
        match inner {
            serde_json::Value::Object(_) => Some(inner.clone()),
            serde_json::Value::String(s) => serde_json::from_str(s).ok(),
            _ => None,
        }
    } else if parsed.get("theme").is_some()
        || parsed.get("fontSize").is_some()
        || parsed.get("uiDensity").is_some()
        || parsed.get("dailyGoal").is_some()
    {
        Some(parsed.clone())
    } else {
        None
    };
    let Some(obj) = settings_obj.as_ref().and_then(|v| v.as_object()) else {
        return fail(
            "设置文件形态无法从源码确认（非 inkwell.settings.v1 设置对象）；只归档不编造格式"
                .into(),
        );
    };

    let settings_dir = target_root.join(".eirvan/settings");
    let _ = fs::create_dir_all(&settings_dir);
    let backup_root = unique_stamp_dir(
        &target_root.join(".eirvan/legacy-import-backups"),
        now_secs(),
    );
    let mut created = Vec::new();
    let mut backups = Vec::new();
    let mut mapped: Vec<String> = Vec::new();
    let mut unmapped: Vec<String> = Vec::new();

    let write_setting = |file: &str,
                         content: &str,
                         key: &str,
                         created: &mut Vec<CreatedFile>,
                         backups: &mut Vec<BackupFile>,
                         mapped: &mut Vec<String>| {
        let dest = settings_dir.join(file);
        let dest_rel = format!(".eirvan/settings/{file}");
        if dest.is_file() && fs::read_to_string(&dest).unwrap_or_default() != content {
            let backup_abs = backup_root.join(file);
            if let Some(parent) = backup_abs.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if fs::copy(&dest, &backup_abs).is_ok() {
                backups.push(BackupFile {
                    path: dest_rel.clone(),
                    backup: format!(
                        ".eirvan/legacy-import-backups/{}/{file}",
                        backup_root
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default()
                    ),
                });
            }
        }
        if fs::write(&dest, content).is_ok() {
            created.push(CreatedFile {
                path: dest_rel,
                sha256: sha256_bytes(content.as_bytes()),
            });
            mapped.push(format!("{key} -> {file}"));
        }
    };

    for (key, value) in obj {
        match key.as_str() {
            "theme" => {
                let name = value.as_str().unwrap_or_default();
                if DARK_THEMES.contains(&name) {
                    write_setting(
                        "theme.txt",
                        "dark",
                        key,
                        &mut created,
                        &mut backups,
                        &mut mapped,
                    );
                } else if LIGHT_THEMES.contains(&name) {
                    write_setting(
                        "theme.txt",
                        "light",
                        key,
                        &mut created,
                        &mut backups,
                        &mut mapped,
                    );
                } else {
                    unmapped.push(format!("{key}（主题 {name} 无对应落点，登记保全）"));
                }
            }
            "fontSize" => {
                if let Some(v) = value.as_f64() {
                    let clamped = v.clamp(11.0, 28.0);
                    write_setting(
                        "font.txt",
                        &clamped.to_string(),
                        key,
                        &mut created,
                        &mut backups,
                        &mut mapped,
                    );
                } else {
                    unmapped.push(format!("{key}（非数字，登记保全）"));
                }
            }
            "uiDensity" => {
                let density = match value.as_str() {
                    Some("compact") => Some("2"),
                    Some("normal") => Some("1"),
                    Some("roomy") => Some("0"),
                    _ => None,
                };
                match density {
                    Some(d) => write_setting(
                        "density.txt",
                        d,
                        key,
                        &mut created,
                        &mut backups,
                        &mut mapped,
                    ),
                    None => unmapped.push(format!("{key}（未知密度值，登记保全）")),
                }
            }
            "dailyGoal" => {
                if let Some(v) = value.as_i64() {
                    write_setting(
                        "goal.txt",
                        &v.to_string(),
                        key,
                        &mut created,
                        &mut backups,
                        &mut mapped,
                    );
                } else {
                    unmapped.push(format!("{key}（非整数，登记保全）"));
                }
            }
            "sidebarWidth" => {
                if let Some(v) = value.as_f64() {
                    let left = v.clamp(160.0, 480.0) as i64;
                    let right = fs::read_to_string(settings_dir.join("layout.txt"))
                        .ok()
                        .and_then(|t| {
                            t.split_whitespace()
                                .nth(1)
                                .and_then(|x| x.parse::<i64>().ok())
                        })
                        .unwrap_or(240);
                    write_setting(
                        "layout.txt",
                        &format!("{left} {right}"),
                        key,
                        &mut created,
                        &mut backups,
                        &mut mapped,
                    );
                } else {
                    unmapped.push(format!("{key}（非数字，登记保全）"));
                }
            }
            _ => {
                if SENSITIVE_KEYS.contains(&key.as_str()) {
                    unmapped.push(format!("{key}（敏感键，只登记键名，值在原归档保全）"));
                } else {
                    unmapped.push(format!("{key}（无落点，登记保全）"));
                }
            }
        }
    }

    let note = format!(
        "设置逐键映射 {} 键，无落点登记保全 {} 键；原归档保留",
        mapped.len(),
        unmapped.len()
    );
    let manifest = ConversionManifest {
        version: 1,
        source_relative_path: item.relative_path.clone(),
        source_sha256: item.sha256.clone(),
        kind: "settings".into(),
        notes: Vec::new(),
        refs: Vec::new(),
        created_files: created,
        backups,
        settings_mapped: mapped,
        settings_unmapped: unmapped,
        note: note.clone(),
    };
    match write_manifest(target_root, &manifest) {
        Ok((rel, _)) => entry(item, LegacyImportAction::Converted, Some(rel), note),
        Err(e) => fail(format!("转换清单写入失败 {e}；原归档保留")),
    }
}

/// 转换全部可确认的需转换项，返回转换条目（并入导入报告）。
pub fn convert_legacy_items(
    scan: &LegacyScanReport,
    target_root: &Path,
    docs: &[DocRef],
) -> Vec<LegacyImportEntry> {
    let mut entries = Vec::new();
    // history 按路径键分组
    let mut history_groups: BTreeMap<String, Vec<&LegacyItem>> = BTreeMap::new();
    for item in &scan.items {
        if item.kind == LegacyKind::HistorySnapshot {
            let parts: Vec<&str> = item.relative_path.split('/').collect();
            if parts.len() >= 3 {
                let key = parts[parts.len() - 2].to_string();
                history_groups.entry(key).or_default().push(item);
            }
        }
    }
    for item in &scan.items {
        if item.tier != LegacyTier::Convert {
            continue;
        }
        let name = item.relative_path.rsplit('/').next().unwrap_or_default();
        let is_sidecar = item.kind == LegacyKind::InkwellSidecar
            || item.relative_path.contains("/resource/tag/")
            || item.relative_path.contains("/resource/data/");
        if is_sidecar && (name == "notes.json" || name == "refs.json") {
            if already_converted(target_root, item) {
                entries.push(entry(
                    item,
                    LegacyImportAction::SkippedIdentical,
                    None,
                    "已转换（幂等跳过）".into(),
                ));
            } else {
                entries.push(convert_sidecar(
                    scan,
                    target_root,
                    docs,
                    item,
                    name == "notes.json",
                ));
            }
        } else if item.kind == LegacyKind::SettingsOrTheme
            && name.to_ascii_lowercase().ends_with(".json")
        {
            if already_converted(target_root, item) {
                entries.push(entry(
                    item,
                    LegacyImportAction::SkippedIdentical,
                    None,
                    "设置已转换（幂等跳过）".into(),
                ));
            } else {
                entries.push(convert_settings(scan, target_root, item));
            }
        }
    }
    for (key, items) in &history_groups {
        entries.push(convert_history(scan, target_root, docs, key, items));
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::legacy_import::scan_legacy_workspace;

    fn write(root: &Path, rel: &str, content: &[u8]) {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn encrypt_sidecar(plain: &str, key: &[u8; 32]) -> String {
        let cipher = aes_gcm::Aes256Gcm::new_from_slice(key).unwrap();
        let iv = [7u8; 12];
        let mut buf = plain.as_bytes().to_vec();
        let tag = cipher
            .encrypt_in_place_detached(
                aes_gcm::aead::generic_array::GenericArray::from_slice(&iv),
                b"",
                &mut buf,
            )
            .unwrap();
        let mut raw = iv.to_vec();
        raw.extend_from_slice(&tag);
        raw.extend_from_slice(&buf);
        format!("FWENC1\n{}", flowriter_core::base64::encode(&raw))
    }

    #[test]
    fn convert_notes_refs_history_settings_end_to_end() {
        let src = tempfile::tempdir().unwrap();
        let s = src.path();
        write(s, "旧文.md", "# 旧文\n引文段落。\n".as_bytes());
        write(
            s,
            ".inkwell/notes.json",
            r#"{"version":1,"files":{"旧文.md":[{"id":"n1","quote":"引文段落","text":"页边想法","ts":1700000000000,"done":false,"occ":1}]}}"#
                .as_bytes(),
        );
        // refs 为加密旁档 + sidecar.key
        let key = [9u8; 32];
        write(
            s,
            "sidecar.key",
            flowriter_core::base64::encode(&key).as_bytes(),
        );
        let refs_plain = r#"{"version":1,"files":{"旧文.md":[{"id":"r1","title":"书名","source":"https://example.com","body":"参考片段","ts":1700000001000}]}}"#;
        write(
            s,
            ".inkwell/refs.json",
            encrypt_sidecar(refs_plain, &key).as_bytes(),
        );
        // history 快照 + 里程碑 + name.txt
        write(s, "history/0123456789abcdef/name.txt", "旧文.md".as_bytes());
        write(
            s,
            "history/0123456789abcdef/1700000000000.md",
            "第一版正文".as_bytes(),
        );
        write(
            s,
            "history/0123456789abcdef/1700000001000.md",
            "第二版正文".as_bytes(),
        );
        write(
            s,
            "history/0123456789abcdef/1700000001000.tag",
            "里程碑".as_bytes(),
        );
        // 设置：可映射 + 无落点 + 敏感键
        write(
            s,
            "inkwell.settings.v1.json",
            r#"{"theme":"midnight","fontSize":19,"uiDensity":"compact","dailyGoal":800,"sidebarWidth":300,"histKeep":500,"aiKeys":{"openai":"secret-value"}}"#
                .as_bytes(),
        );

        let tdir = tempfile::tempdir().unwrap();
        let mut ws = crate::Workspace::create(tdir.path().join("ws"), "测试").unwrap();
        let root = ws.root().to_path_buf();
        // 预置旧设置，验证冲突备份
        write(&root, ".eirvan/settings/theme.txt", b"light");
        let scan = scan_legacy_workspace(s).unwrap();
        let report = ws.import_legacy(&scan).unwrap();
        assert_eq!(
            report.count(LegacyImportAction::Converted),
            4,
            "{}",
            report.render()
        );
        assert_eq!(report.count(LegacyImportAction::ConversionFailed), 0);
        // 原归档保留
        let notes_entry = report
            .entries
            .iter()
            .find(|e| {
                e.relative_path == ".inkwell/notes.json" && e.action == LegacyImportAction::Archived
            })
            .unwrap();
        assert!(join_rel(&root, notes_entry.destination.as_ref().unwrap()).is_file());
        // 便条/参考转换落位且可查看
        let notes = ws.legacy_notes();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].text, "页边想法");
        assert_eq!(notes[0].document, "Documents/旧文.md");
        assert!(notes[0].document_id.is_some());
        let refs = ws.legacy_refs();
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].body, "参考片段");
        assert!(ws.legacy_notes_report().contains("页边想法"));
        // 设置逐键映射 + 无落点登记（敏感值不抄录）
        let settings = root.join(".eirvan/settings");
        assert_eq!(
            fs::read_to_string(settings.join("theme.txt")).unwrap(),
            "dark"
        );
        assert_eq!(fs::read_to_string(settings.join("font.txt")).unwrap(), "19");
        assert_eq!(
            fs::read_to_string(settings.join("density.txt")).unwrap(),
            "2"
        );
        assert_eq!(
            fs::read_to_string(settings.join("goal.txt")).unwrap(),
            "800"
        );
        assert_eq!(
            fs::read_to_string(settings.join("layout.txt")).unwrap(),
            "300 240"
        );
        let manifest_text = fs::read_dir(root.join(".eirvan/legacy-converted"))
            .unwrap()
            .flatten()
            .map(|e| fs::read_to_string(e.path()).unwrap_or_default())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(manifest_text.contains("histKeep"));
        assert!(manifest_text.contains("aiKeys"));
        assert!(!manifest_text.contains("secret-value"));
        // history 映射到时光机：列出 + 恢复旧快照
        let doc_id = ws
            .list_documents()
            .iter()
            .find(|d| d.display_name == "旧文")
            .unwrap()
            .object_id;
        let versions = ws.history(doc_id).unwrap();
        let old: Vec<_> = versions
            .iter()
            .filter(|v| v.ts < 1_800_000_000_000)
            .collect();
        assert_eq!(old.len(), 2, "{versions:?}");
        assert_eq!(old[1].tag.as_deref(), Some("里程碑"));
        ws.restore_version(doc_id, 1700000000000).unwrap();
        assert_eq!(ws.read_document(doc_id).unwrap(), "第一版正文");
        // 重开后转换数据仍在
        let ws2 = crate::Workspace::open(&root).unwrap();
        assert_eq!(ws2.legacy_notes().len(), 1);
        assert_eq!(ws2.legacy_refs().len(), 1);
        // 重复导入幂等：转换跳过，不重复产生便条
        let mut ws3 = crate::Workspace::open(&root).unwrap();
        let scan2 = scan_legacy_workspace(s).unwrap();
        let report2 = ws3.import_legacy(&scan2).unwrap();
        assert_eq!(
            report2.count(LegacyImportAction::Converted),
            0,
            "{}",
            report2.render()
        );
        assert_eq!(ws3.legacy_notes().len(), 1);
        // 撤销最近一次导入（第二次，跳过为主）后撤销第一次：转换回滚
        let report_json = join_rel(
            &root,
            &report.report_path.clone().unwrap().replace(".md", ".json"),
        );
        let (undone, kept) = ws3.undo_legacy_import(Some(&report_json)).unwrap();
        assert!(undone > 0, "undone={undone} kept={kept}");
        assert!(ws3.legacy_notes().is_empty());
        assert!(ws3.legacy_refs().is_empty());
        // 设置恢复备份的 light，导入文档删除
        assert_eq!(
            fs::read_to_string(settings.join("theme.txt")).unwrap(),
            "light"
        );
        assert!(!root.join("Documents/旧文.md").exists());
    }

    #[test]
    fn convert_failures_reported_and_archive_kept() {
        let src = tempfile::tempdir().unwrap();
        let s = src.path();
        write(s, "文.md", "正文".as_bytes());
        // 加密旁档但无 sidecar.key
        write(s, ".inkwell/notes.json", b"FWENC1\naGVsbG8=");
        // 设置形态无法确认
        write(s, "inkwell.settings.v1.json", br#"{"unknownShape":true}"#);
        // history 无 name.txt
        write(
            s,
            "history/0123456789abcdef/1700000000000.md",
            "旧版".as_bytes(),
        );
        let tdir = tempfile::tempdir().unwrap();
        let mut ws = crate::Workspace::create(tdir.path().join("ws"), "测试").unwrap();
        let root = ws.root().to_path_buf();
        let scan = scan_legacy_workspace(s).unwrap();
        let report = ws.import_legacy(&scan).unwrap();
        assert_eq!(
            report.count(LegacyImportAction::ConversionFailed),
            3,
            "{}",
            report.render()
        );
        assert!(report.render().contains("原归档保留"));
        // 原归档文件都在
        for e in report
            .entries
            .iter()
            .filter(|e| e.action == LegacyImportAction::Archived)
        {
            assert!(
                join_rel(&root, e.destination.as_ref().unwrap()).is_file(),
                "{}",
                e.relative_path
            );
        }
        assert!(ws.legacy_notes().is_empty());
    }
}
