//! 工作空间与文档仓库：手册 5.3（统一对象模型）、5.4（目录规范）、
//! 第 51 章（本地优先）的第一块可运行实现。
//!
//! 原则：
//! - 用户内容是普通 `.md` 文件，放在 `Documents/`，不进专有格式（5.5.1）。
//! - 对象身份（UUIDv7）与文件名、路径无关，重命名/移动不改变（5.3.3）。
//! - `.eirvan/` 只存身份、注册表、索引等管理数据；注册表丢失或损坏时
//!   可以扫描内容文件重建，原始文档不因此丢失（5.4.2）。
//! - 所有写入走存储层的原子写入（8.12.3），同名文件不静默覆盖（5.4.3）。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use eirvan_domain::{ObjectId, ObjectType};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub mod command_registry;
pub mod legacy_convert;
pub mod legacy_import;
pub use legacy_convert::{ConvertedNote, ConvertedRef};
pub use legacy_import::{
    import_legacy_workspace, scan_legacy_workspace, undo_legacy_import, BrokenLink,
    LegacyImportAction, LegacyImportEntry, LegacyImportReport, LegacyItem, LegacyKind,
    LegacyScanReport, LegacyTier,
};

pub const SCHEMA_VERSION: u32 = 1;

const META_REL: &str = ".eirvan/workspace.json";
const REGISTRY_REL: &str = ".eirvan/database/objects.json";
const TRASH_REL: &str = ".eirvan/trash";
const DOCUMENTS_REL: &str = "Documents";

/// 手册 5.4.1 的默认目录结构（逻辑职责固定，名称后续可配置）。
const WORKSPACE_DIRS: &[&str] = &[
    ".eirvan/database",
    ".eirvan/indexes",
    ".eirvan/cache",
    ".eirvan/recovery",
    ".eirvan/history",
    ".eirvan/logs",
    ".eirvan/settings",
    TRASH_REL,
    DOCUMENTS_REL,
    "Assets/Images",
    "Assets/Audio",
    "Assets/Video",
    "Assets/Attachments",
    "Assets/Scores",
    "Assets/Previews",
    "Native/Workbooks",
    "Native/Capsules",
    "Native/Replays",
    "Native/ComplexDocuments",
    "Archive",
    "Exports",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceMeta {
    pub workspace_id: String,
    pub name: String,
    pub schema_version: u32,
    pub created_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LifecycleState {
    Active,
    Trashed,
}

/// 对象注册记录（手册 5.3.2 的逻辑字段子集；其余字段随模块接入再补）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObjectRecord {
    pub object_id: ObjectId,
    pub object_type: ObjectType,
    pub schema_version: u32,
    pub created_at: i64,
    pub modified_at: i64,
    pub display_name: String,
    /// 相对工作空间根的路径，统一用 `/` 分隔，与磁盘位置无关（5.4.4）。
    pub relative_path: String,
    pub workspace_id: String,
    pub lifecycle_state: LifecycleState,
    /// 资源内容哈希（SHA-256 十六进制）；文档为 None。手册 5.7.3：
    /// 资源 ID 与内容哈希是两回事，哈希只用于判重与完整性校验。
    #[serde(default)]
    pub content_hash: Option<String>,
    #[serde(default)]
    pub file_size: Option<u64>,
    #[serde(default)]
    pub mime_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub object_id: ObjectId,
    pub display_name: String,
    /// 正文中的命中次数（标题命中记 0 次但仍返回）。
    pub matches: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum WorkspaceError {
    #[error("路径 {path} 操作失败：{source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{0} 不是 EIRVAN 工作空间（缺少 .eirvan/workspace.json）")]
    NotAWorkspace(PathBuf),
    #[error("工作空间元数据损坏：{path}（{message}）")]
    Corrupt { path: PathBuf, message: String },
    #[error("对象不存在或已删除：{0}")]
    ObjectNotFound(ObjectId),
    #[error("标题无效：{0:?}")]
    InvalidTitle(String),
    #[error("{0}")]
    Invalid(String),
    #[error("文件操作失败：{0}")]
    IoPlain(#[from] std::io::Error),
    #[error(transparent)]
    Storage(#[from] eirvan_storage::StorageError),
}

type Result<T> = std::result::Result<T, WorkspaceError>;

fn io(path: &Path) -> impl Fn(std::io::Error) -> WorkspaceError + '_ {
    move |source| WorkspaceError::Io {
        path: path.to_owned(),
        source,
    }
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// 把用户标题变成 Windows 兼容的文件名主干（手册 5.4.3）：
/// 支持中文/空格/Unicode；非法字符替换为 `-`；保留名加后缀；不静默截断身份。
pub fn sanitize_title(title: &str) -> Result<String> {
    let mut stem: String = title
        .trim()
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '-'
            } else {
                c
            }
        })
        .collect();
    stem = stem.trim().trim_end_matches(['.', ' ']).to_owned();
    if stem.chars().count() > 100 {
        stem = stem
            .chars()
            .take(100)
            .collect::<String>()
            .trim_end()
            .to_owned();
    }
    if stem.is_empty() || stem.chars().all(|c| c == '-' || c == '.') {
        return Err(WorkspaceError::InvalidTitle(title.to_owned()));
    }
    const RESERVED: &[&str] = &[
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if RESERVED.contains(&stem.to_ascii_uppercase().as_str()) {
        stem.push('_');
    }
    Ok(stem)
}

#[derive(Debug, Clone)]
pub struct PluginInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub permissions: Vec<String>,
    pub commands: Vec<String>,
    pub valid: bool,
    pub error: String,
    pub folder: String,
    pub enabled: bool,
}

#[derive(Debug, Clone)]
pub struct Announcement {
    pub id: String,
    pub revision: u64,
    pub title: String,
    pub summary: String,
    pub body: String,
    pub category: String,
    pub severity: String,
    pub published_at: i64,
    pub read: bool,
    /// None=未签名，Some(true)=签名有效，Some(false)=签名无效/缺失（已配置可信公钥时）
    pub signed: Option<bool>,
}

/// 公告签名载荷（规范化拼接，签名与验签共用）。
pub fn announcement_payload(
    id: &str,
    revision: u64,
    title: &str,
    summary: &str,
    body: &str,
    published_at: i64,
) -> String {
    format!("{id}|{revision}|{title}|{summary}|{body}|{published_at}")
}

fn hex_bytes(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

/// 用 Ed25519 私钥种子（32 字节 hex）签公告，返回签名 hex。发布方工具。
pub fn sign_announcement(seed_hex: &str, payload: &str) -> Option<String> {
    use ed25519_dalek::{Signer, SigningKey};
    let seed: [u8; 32] = hex_bytes(seed_hex)?.try_into().ok()?;
    let key = SigningKey::from_bytes(&seed);
    Some(
        key.sign(payload.as_bytes())
            .to_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

/// 由私钥种子导出公钥 hex。
pub fn announcement_pubkey(seed_hex: &str) -> Option<String> {
    use ed25519_dalek::SigningKey;
    let seed: [u8; 32] = hex_bytes(seed_hex)?.try_into().ok()?;
    Some(
        SigningKey::from_bytes(&seed)
            .verifying_key()
            .to_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

fn verify_announcement(pubkey_hex: &str, payload: &str, signature_hex: &str) -> bool {
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};
    let Some(pk) = hex_bytes(pubkey_hex).and_then(|b| <[u8; 32]>::try_from(b).ok()) else {
        return false;
    };
    let Some(sig) = hex_bytes(signature_hex).and_then(|b| <[u8; 64]>::try_from(b).ok()) else {
        return false;
    };
    let Ok(key) = VerifyingKey::from_bytes(&pk) else {
        return false;
    };
    key.verify(payload.as_bytes(), &Signature::from_bytes(&sig))
        .is_ok()
}

/// 解析 Markdown 围栏代码块：(语言, 起始行 1-based, 行数, 首行预览)。
pub fn parse_code_blocks(content: &str) -> Vec<(String, usize, usize, String)> {
    let mut out = Vec::new();
    let mut in_block: Option<(String, usize, Vec<String>)> = None;
    for (i, line) in content.lines().enumerate() {
        let trimmed = line.trim_start();
        if let Some((lang, start, lines)) = &mut in_block {
            if trimmed.starts_with("```") {
                let first = lines.first().cloned().unwrap_or_default();
                out.push((lang.clone(), *start, lines.len(), first));
                in_block = None;
            } else {
                lines.push(line.to_string());
            }
        } else if let Some(rest) = trimmed.strip_prefix("```") {
            let lang = rest
                .trim()
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_string();
            in_block = Some((lang, i + 1, Vec::new()));
        }
    }
    if let Some((lang, start, lines)) = in_block {
        let first = lines.first().cloned().unwrap_or_default();
        out.push((lang, start, lines.len(), first));
    }
    out
}

/// 提取全部代码块（含代码内容）：(语言, 起始行, 代码)。
pub fn code_block_bodies(content: &str) -> Vec<(String, usize, String)> {
    let mut out = Vec::new();
    let mut in_block: Option<(String, usize, Vec<String>)> = None;
    for (i, line) in content.lines().enumerate() {
        let trimmed = line.trim_start();
        if let Some((lang, start, lines)) = &mut in_block {
            if trimmed.starts_with("```") {
                out.push((lang.clone(), *start, lines.join("\n")));
                in_block = None;
            } else {
                lines.push(line.to_string());
            }
        } else if let Some(rest) = trimmed.strip_prefix("```") {
            let lang = rest
                .trim()
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_string();
            in_block = Some((lang, i + 1, Vec::new()));
        }
    }
    if let Some((lang, start, lines)) = in_block {
        out.push((lang, start, lines.join("\n")));
    }
    out
}

/// 运行一段 Python 代码（手册第 19 章代码运行）：独立子进程、临时目录为
/// 工作目录、5 秒超时强杀、输出上限 64KB。只在用户主动点击运行时调用。
pub fn run_python_code(code: &str) -> std::result::Result<String, String> {
    run_code("python", code)
}

/// 运行代码块：python/py 用 python3/python，js/javascript 用 node。
pub fn run_code(lang: &str, code: &str) -> std::result::Result<String, String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let (exes, arg): (&[&str], &str) = match lang {
        "python" | "py" => (&["python3", "python"], "-c"),
        "js" | "javascript" => (&["node"], "-e"),
        _ => return Err(format!("暂不支持运行 {lang} 代码块")),
    };
    let mut last_err = String::new();
    for exe in exes {
        let child = Command::new(exe)
            .arg(arg)
            .arg(code)
            .current_dir(std::env::temp_dir())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                last_err = e.to_string();
                continue;
            }
        };
        let mut out_pipe = child.stdout.take();
        let mut err_pipe = child.stderr.take();
        let out_thread = std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(p) = out_pipe.as_mut() {
                let _ = p.by_ref().take(64 * 1024).read_to_end(&mut buf);
            }
            buf
        });
        let err_thread = std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(p) = err_pipe.as_mut() {
                let _ = p.by_ref().take(64 * 1024).read_to_end(&mut buf);
            }
            buf
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break Some(s),
                Ok(None) => {
                    if std::time::Instant::now() > deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        break None;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                Err(e) => return Err(format!("等待子进程失败：{e}")),
            }
        };
        let stdout = String::from_utf8_lossy(&out_thread.join().unwrap_or_default()).to_string();
        let stderr = String::from_utf8_lossy(&err_thread.join().unwrap_or_default()).to_string();
        return match status {
            None => Ok(format!("{stdout}{stderr}\n[超时 5 秒，已终止]")),
            Some(s) if s.success() => Ok(if stdout.is_empty() {
                "(无输出)".into()
            } else {
                stdout
            }),
            Some(s) => Ok(format!(
                "{stdout}{stderr}\n[退出码 {}]",
                s.code().unwrap_or(-1)
            )),
        };
    }
    Err(format!(
        "找不到 {lang} 解释器（{}）：{last_err}",
        exes.join("/")
    ))
}

/// 格式化 Markdown 表格：对齐列宽（中文按双宽），分隔行统一为 ---。
/// 返回 (新内容, 表格数)。代码块内的竖线行不动。
pub fn format_tables(content: &str) -> (String, usize) {
    fn display_width(s: &str) -> usize {
        s.chars()
            .map(|c| {
                if ('\u{3400}'..='\u{9fff}').contains(&c)
                    || ('\u{f900}'..='\u{faff}').contains(&c)
                    || ('\u{ff00}'..='\u{ffef}').contains(&c)
                {
                    2
                } else {
                    1
                }
            })
            .sum()
    }
    fn parse_row(line: &str) -> Option<Vec<String>> {
        let t = line.trim();
        if !t.starts_with('|') || !t.ends_with('|') || t.len() < 2 {
            return None;
        }
        Some(
            t[1..t.len() - 1]
                .split('|')
                .map(|c| c.trim().to_string())
                .collect(),
        )
    }
    fn is_separator(cells: &[String]) -> bool {
        !cells.is_empty()
            && cells.iter().all(|c| {
                !c.is_empty()
                    && c.chars().all(|ch| ch == '-' || ch == ':' || ch == ' ')
                    && c.contains('-')
            })
    }
    let lines: Vec<&str> = content.lines().collect();
    let mut out: Vec<String> = Vec::new();
    let mut tables = 0usize;
    let mut i = 0usize;
    let mut in_code = false;
    while i < lines.len() {
        if lines[i].trim_start().starts_with("```") {
            in_code = !in_code;
            out.push(lines[i].to_string());
            i += 1;
            continue;
        }
        if !in_code && parse_row(lines[i]).is_some() {
            let start = i;
            let mut rows: Vec<Vec<String>> = Vec::new();
            while i < lines.len() {
                match parse_row(lines[i]) {
                    Some(cells) => {
                        rows.push(cells);
                        i += 1;
                    }
                    None => break,
                }
            }
            // 至少两行且第二行是分隔行才算表格
            if rows.len() >= 2 && is_separator(&rows[1]) {
                tables += 1;
                let cols = rows.iter().map(|r| r.len()).max().unwrap_or(0);
                let mut widths = vec![3usize; cols];
                for (ri, row) in rows.iter().enumerate() {
                    if ri == 1 {
                        continue;
                    }
                    for (ci, cell) in row.iter().enumerate() {
                        widths[ci] = widths[ci].max(display_width(cell));
                    }
                }
                for (ri, row) in rows.iter().enumerate() {
                    let mut line = String::from("|");
                    for ci in 0..cols {
                        if ri == 1 {
                            line.push_str(&format!(" {} |", "-".repeat(widths[ci])));
                        } else {
                            let cell = row.get(ci).cloned().unwrap_or_default();
                            let pad = widths[ci] - display_width(&cell);
                            line.push_str(&format!(" {}{} |", cell, " ".repeat(pad)));
                        }
                    }
                    out.push(line);
                }
            } else {
                for line in &lines[start..i] {
                    out.push(line.to_string());
                }
            }
            continue;
        }
        out.push(lines[i].to_string());
        i += 1;
    }
    let mut result = out.join("\n");
    if content.ends_with('\n') {
        result.push('\n');
    }
    (result, tables)
}

/// 列表自动续行：prev 到 new 只多了行尾一个换行、且该行是列表项时，
/// 返回插入续行标记后的文本和光标应落的 UTF-8 字节偏移。
pub fn list_continuation(prev: &str, new: &str) -> Option<(String, usize)> {
    if new.len() != prev.len() + 1 {
        return None;
    }
    let p = prev
        .bytes()
        .zip(new.bytes())
        .position(|(a, b)| a != b)
        .unwrap_or(prev.len());
    if new.as_bytes().get(p) != Some(&b'\n') || &new[p + 1..] != &prev[p..] {
        return None;
    }
    // 换行必须在行尾
    if p < prev.len() && prev.as_bytes()[p] != b'\n' {
        return None;
    }
    let line_start = prev[..p].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let line = &prev[line_start..p];
    let indent_len = line.len() - line.trim_start().len();
    let indent = &line[..indent_len];
    let rest = &line[indent_len..];
    let marker = if rest.starts_with("> ") && !rest[2..].trim().is_empty() {
        "> ".to_string()
    } else if let Some(after) = rest
        .strip_prefix("- [ ] ")
        .or_else(|| rest.strip_prefix("- [x] "))
        .or_else(|| rest.strip_prefix("- [X] "))
    {
        if after.trim().is_empty() {
            return None;
        }
        "- [ ] ".to_string()
    } else if (rest.starts_with("- ") || rest.starts_with("* ") || rest.starts_with("+ "))
        && !rest[2..].trim().is_empty()
    {
        format!("{} ", &rest[..1])
    } else {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            return None;
        }
        let after_num = &rest[digits.len()..];
        if !(after_num.starts_with(". ") || after_num.starts_with(") "))
            || after_num[2..].trim().is_empty()
        {
            return None;
        }
        let n: u64 = digits.parse().ok()?;
        format!("{}{} ", n + 1, &after_num[..1])
    };
    let insert = format!("{indent}{marker}");
    let mut out = String::with_capacity(new.len() + insert.len());
    out.push_str(&new[..p + 1]);
    out.push_str(&insert);
    out.push_str(&new[p + 1..]);
    Some((out, p + 1 + insert.len()))
}

pub const CURRENT_VERSION: &str = "0.1.0";

#[derive(Debug, Clone)]
pub struct UpdateInfo {
    pub current: String,
    pub latest: String,
    pub has_update: bool,
    pub notes: String,
    pub download_url: String,
    pub error: String,
    /// None=未签名，Some(true)=签名有效，Some(false)=签名无效/缺失（已配置可信公钥时）
    pub signed: Option<bool>,
}

/// 更新清单签名载荷。
pub fn update_payload(version: &str, notes: &str, download_url: &str, sha256: &str) -> String {
    format!("{version}|{notes}|{download_url}|{sha256}")
}

pub struct Workspace {
    root: PathBuf,
    meta: WorkspaceMeta,
    objects: Vec<ObjectRecord>,
    /// 时光机：快照存于 `.eirvan/history/`，以对象 ID 为键（手册第 40 章）。
    history: eirvan_time_machine::TimeMachine,
    /// 全文搜索倒排索引（手册第 35 章），首次搜索时懒加载/构建。
    search_index: std::cell::RefCell<Option<SearchIndex>>,
}

/// 一个历史版本（时光机快照）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionInfo {
    /// 版本时间戳（毫秒），恢复时用它指定版本。
    pub ts: u64,
    pub size: u64,
    /// 里程碑标签；普通自动快照为 None。
    pub tag: Option<String>,
}

impl Workspace {
    /// 在 `root` 创建工作空间；若已是工作空间则直接打开（幂等）。
    /// 目录里已有 `.md` 文件时一并登记，不动原文件。
    pub fn create(root: impl Into<PathBuf>, name: &str) -> Result<Self> {
        let root = root.into();
        if root.join(META_REL).is_file() {
            return Self::open(root);
        }
        for dir in WORKSPACE_DIRS {
            let p = root.join(dir);
            std::fs::create_dir_all(&p).map_err(io(&p))?;
        }
        let meta = WorkspaceMeta {
            workspace_id: uuid::Uuid::now_v7().to_string(),
            name: name.to_owned(),
            schema_version: SCHEMA_VERSION,
            created_at: now_secs(),
        };
        let meta_path = root.join(META_REL);
        let json = serde_json::to_vec_pretty(&meta).expect("meta serializes");
        eirvan_storage::atomic_write(&meta_path, &json)?;
        let history = eirvan_time_machine::TimeMachine::new(root.join(".eirvan"));
        let mut ws = Self {
            root,
            meta,
            objects: Vec::new(),
            history,
            search_index: std::cell::RefCell::new(None),
        };
        ws.rebuild_registry()?;
        if ws.list_documents().is_empty() {
            ws.create_document(
                "Welcome",
                "# Welcome\n\n这是你的 EIRVAN 工作空间。文档就是普通的 Markdown 文件，\n放在 Documents 文件夹里，随时可以用任何编辑器打开。\n",
            )?;
        }
        Ok(ws)
    }

    /// 打开已有工作空间。注册表缺失/损坏时扫描内容文件重建（5.4.2）。
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        let meta_path = root.join(META_REL);
        if !meta_path.is_file() {
            return Err(WorkspaceError::NotAWorkspace(root));
        }
        let raw = std::fs::read(&meta_path).map_err(io(&meta_path))?;
        let meta: WorkspaceMeta =
            serde_json::from_slice(&raw).map_err(|e| WorkspaceError::Corrupt {
                path: meta_path.clone(),
                message: e.to_string(),
            })?;
        let registry_path = root.join(REGISTRY_REL);
        let objects = std::fs::read(&registry_path)
            .ok()
            .and_then(|raw| serde_json::from_slice::<Vec<ObjectRecord>>(&raw).ok());
        let history = eirvan_time_machine::TimeMachine::new(root.join(".eirvan"));
        let mut ws = Self {
            root,
            meta,
            objects: objects.unwrap_or_default(),
            history,
            search_index: std::cell::RefCell::new(None),
        };
        // 注册表不可用或有未登记文件时修复；已有记录的身份保持不变。
        ws.rebuild_registry()?;
        Ok(ws)
    }

    pub fn meta(&self) -> &WorkspaceMeta {
        &self.meta
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn save_registry(&self) -> Result<()> {
        let path = self.root.join(REGISTRY_REL);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(io(dir))?;
        }
        let json = serde_json::to_vec_pretty(&self.objects).expect("registry serializes");
        eirvan_storage::atomic_write(&path, &json)?;
        Ok(())
    }

    fn record(&self, id: ObjectId) -> Result<&ObjectRecord> {
        self.objects
            .iter()
            .find(|o| o.object_id == id && o.lifecycle_state == LifecycleState::Active)
            .ok_or(WorkspaceError::ObjectNotFound(id))
    }

    fn record_mut(&mut self, id: ObjectId) -> Result<&mut ObjectRecord> {
        self.objects
            .iter_mut()
            .find(|o| o.object_id == id)
            .ok_or(WorkspaceError::ObjectNotFound(id))
    }

    fn abs(&self, relative_path: &str) -> PathBuf {
        relative_path
            .split('/')
            .fold(self.root.clone(), |p, part| p.join(part))
    }

    /// 在 Documents 里找一个不冲突的文件名：`标题.md`、`标题 (2).md`……
    fn unique_document_name(&self, stem: &str) -> String {
        let dir = self.root.join(DOCUMENTS_REL);
        let mut candidate = format!("{stem}.md");
        let mut n = 2;
        while dir.join(&candidate).exists() {
            candidate = format!("{stem} ({n}).md");
            n += 1;
        }
        candidate
    }

    pub fn create_document(&mut self, title: &str, content: &str) -> Result<ObjectId> {
        let stem = sanitize_title(title)?;
        let file_name = self.unique_document_name(&stem);
        let relative_path = format!("{DOCUMENTS_REL}/{file_name}");
        let abs = self.abs(&relative_path);
        eirvan_storage::atomic_write(&abs, content.as_bytes())?;
        let now = now_secs();
        let record = ObjectRecord {
            object_id: ObjectId::new(),
            object_type: ObjectType::DocumentMarkdown,
            schema_version: SCHEMA_VERSION,
            created_at: now,
            modified_at: now,
            display_name: stem,
            relative_path,
            workspace_id: self.meta.workspace_id.clone(),
            lifecycle_state: LifecycleState::Active,
            content_hash: None,
            file_size: None,
            mime_type: None,
        };
        let id = record.object_id;
        self.objects.push(record);
        if let Err(e) = self.save_registry() {
            // 注册失败则回滚文件，避免留下无身份的孤儿文档。
            self.objects.retain(|o| o.object_id != id);
            let _ = std::fs::remove_file(&abs);
            return Err(e);
        }
        // 初始版本进时光机；快照失败不影响文档本身已保存的事实。
        let _ = self.history.save(id, content);
        self.index_upsert(id, content);
        Ok(id)
    }

    pub fn read_document(&self, id: ObjectId) -> Result<String> {
        let path = self.abs(&self.record(id)?.relative_path);
        std::fs::read_to_string(&path).map_err(io(&path))
    }

    pub fn save_document(&mut self, id: ObjectId, content: &str) -> Result<()> {
        let path = self.abs(&self.record(id)?.relative_path);
        eirvan_storage::atomic_write(&path, content.as_bytes())?;
        self.record_mut(id)?.modified_at = now_secs();
        self.save_registry()?;
        // 每次保存自动留一个历史版本（内容未变时内部去重，不产生新版本）。
        let _ = self.history.save(id, content);
        self.index_upsert(id, content);
        Ok(())
    }

    /// 某篇文档的全部历史版本，由旧到新。
    pub fn history(&self, id: ObjectId) -> Result<Vec<VersionInfo>> {
        let _ = self.record(id)?;
        Ok(self
            .history
            .list(id)
            .into_iter()
            .map(|h| VersionInfo {
                ts: h.ts,
                size: h.size,
                tag: h.tag,
            })
            .collect())
    }

    pub fn read_version(&self, id: ObjectId, ts: u64) -> Result<String> {
        let _ = self.record(id)?;
        self.history
            .read(id, ts)
            .ok_or(WorkspaceError::ObjectNotFound(id))
    }

    /// 恢复到某个历史版本。恢复前先把当前内容留一份版本，
    /// 所以恢复本身也可撤销，不会丢掉恢复前的状态。
    pub fn restore_version(&mut self, id: ObjectId, ts: u64) -> Result<()> {
        let old = self.read_version(id, ts)?;
        let current = self.read_document(id)?;
        let _ = self.history.save(id, &current);
        self.save_document(id, &old)
    }

    /// 把当前内容标记为里程碑版本（带名字，清理时保留）。
    pub fn milestone(&mut self, id: ObjectId, tag: &str) -> Result<()> {
        let current = self.read_document(id)?;
        if self.history.milestone(id, &current, tag) {
            Ok(())
        } else {
            Err(WorkspaceError::ObjectNotFound(id))
        }
    }

    /// 重命名只改文件名与显示名，对象 ID 不变（5.3.3）。
    pub fn rename_document(&mut self, id: ObjectId, new_title: &str) -> Result<()> {
        let stem = sanitize_title(new_title)?;
        let old_rel = self.record(id)?.relative_path.clone();
        if self.record(id)?.display_name == stem {
            return Ok(());
        }
        let file_name = self.unique_document_name(&stem);
        let new_rel = format!("{DOCUMENTS_REL}/{file_name}");
        let (old_abs, new_abs) = (self.abs(&old_rel), self.abs(&new_rel));
        std::fs::rename(&old_abs, &new_abs).map_err(io(&old_abs))?;
        let record = self.record_mut(id)?;
        record.display_name = stem;
        record.relative_path = new_rel;
        record.modified_at = now_secs();
        self.save_registry()
    }

    /// 删除先进回收站（`.eirvan/trash/<id>.md`），可恢复，不直接抹掉。
    pub fn trash_document(&mut self, id: ObjectId) -> Result<()> {
        let rel = self.record(id)?.relative_path.clone();
        let trash_dir = self.root.join(TRASH_REL);
        std::fs::create_dir_all(&trash_dir).map_err(io(&trash_dir))?;
        let from = self.abs(&rel);
        let to = trash_dir.join(format!("{id}.md"));
        std::fs::rename(&from, &to).map_err(io(&from))?;
        let record = self.record_mut(id)?;
        record.lifecycle_state = LifecycleState::Trashed;
        record.modified_at = now_secs();
        self.save_registry()?;
        self.index_remove(id);
        Ok(())
    }

    pub fn restore_document(&mut self, id: ObjectId) -> Result<()> {
        let record = self
            .objects
            .iter()
            .find(|o| o.object_id == id && o.lifecycle_state == LifecycleState::Trashed)
            .ok_or(WorkspaceError::ObjectNotFound(id))?;
        let (stem, old_rel) = (record.display_name.clone(), record.relative_path.clone());
        let rel = if self.abs(&old_rel).exists() {
            format!("{DOCUMENTS_REL}/{}", self.unique_document_name(&stem))
        } else {
            old_rel
        };
        let from = self.root.join(TRASH_REL).join(format!("{id}.md"));
        let to = self.abs(&rel);
        std::fs::rename(&from, &to).map_err(io(&from))?;
        let record = self.record_mut(id)?;
        record.relative_path = rel;
        record.lifecycle_state = LifecycleState::Active;
        record.modified_at = now_secs();
        self.save_registry()?;
        if let Ok(content) = self.read_document(id) {
            self.index_upsert(id, &content);
        }
        Ok(())
    }

    /// 回收站里的文档（可恢复）。
    pub fn list_trashed(&self) -> Vec<&ObjectRecord> {
        let mut docs: Vec<_> = self
            .objects
            .iter()
            .filter(|o| {
                o.lifecycle_state == LifecycleState::Trashed
                    && o.object_type == ObjectType::DocumentMarkdown
            })
            .collect();
        docs.sort_by(|a, b| a.display_name.cmp(&b.display_name));
        docs
    }

    pub fn list_documents(&self) -> Vec<&ObjectRecord> {
        let mut docs: Vec<_> = self
            .objects
            .iter()
            .filter(|o| {
                o.lifecycle_state == LifecycleState::Active
                    && o.object_type == ObjectType::DocumentMarkdown
            })
            .collect();
        docs.sort_by(|a, b| a.display_name.cmp(&b.display_name));
        docs
    }

    /// 单篇文档指纹：修改时间 + 大小 + 文件 mtime 纳秒。
    fn doc_fingerprint(&self, doc: &ObjectRecord) -> String {
        let (size, mtime_ns) = std::fs::metadata(self.abs(&doc.relative_path))
            .map(|m| {
                let ns = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                (m.len(), ns)
            })
            .unwrap_or((0, 0));
        format!("{}:{}:{}", doc.modified_at, size, mtime_ns)
    }

    fn index_path(&self) -> PathBuf {
        self.root.join(".eirvan/indexes/search-index.json")
    }

    fn persist_index(&self, index: &SearchIndex) {
        let docs: std::collections::HashMap<String, serde_json::Value> = self
            .list_documents()
            .iter()
            .filter_map(|doc| {
                let tokens = index.doc_tokens.get(&doc.object_id)?;
                Some((
                    doc.object_id.to_string(),
                    serde_json::json!({
                        "fp": self.doc_fingerprint(doc),
                        "tokens": tokens.iter().collect::<Vec<_>>(),
                    }),
                ))
            })
            .collect();
        let data = serde_json::json!({ "version": 2, "docs": docs });
        if let Ok(json) = serde_json::to_vec(&data) {
            let _ = std::fs::create_dir_all(self.root.join(".eirvan/indexes"));
            let _ = eirvan_storage::atomic_write(&self.index_path(), &json);
        }
    }

    /// 读落盘索引：逐篇比指纹，没变的直接复用，变了的标 stale
    /// 只重索引那几篇，不全量重建。
    fn load_index(&self) -> Option<SearchIndex> {
        let raw = std::fs::read(self.index_path()).ok()?;
        let data: serde_json::Value = serde_json::from_slice(&raw).ok()?;
        let saved = data["docs"].as_object()?;
        let mut index = SearchIndex::default();
        for doc in self.list_documents() {
            match saved.get(&doc.object_id.to_string()) {
                Some(entry) if entry["fp"].as_str() == Some(self.doc_fingerprint(doc).as_str()) => {
                    let tokens: std::collections::HashSet<String> = entry["tokens"]
                        .as_array()
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|t| t.as_str().map(str::to_owned))
                                .collect()
                        })
                        .unwrap_or_default();
                    for token in &tokens {
                        index
                            .postings
                            .entry(token.clone())
                            .or_default()
                            .insert(doc.object_id);
                    }
                    index.doc_tokens.insert(doc.object_id, tokens);
                }
                _ => {
                    index.stale.insert(doc.object_id);
                }
            }
        }
        Some(index)
    }

    /// 确保索引可用：内存里有就用；否则读落盘索引（指纹校验）；
    /// 再不行全量构建并落盘。
    fn ensure_index(&self) {
        if self.search_index.borrow().is_some() {
            return;
        }
        let index = self.load_index().unwrap_or_else(|| {
            let mut index = SearchIndex::default();
            for doc in self.list_documents() {
                if let Ok(content) = self.read_document(doc.object_id) {
                    index.upsert(doc.object_id, &content);
                }
            }
            index.dirty = false;
            self.persist_index(&index);
            index
        });
        *self.search_index.borrow_mut() = Some(index);
    }

    fn index_upsert(&self, id: ObjectId, _content: &str) {
        if let Some(index) = self.search_index.borrow_mut().as_mut() {
            index.stale.insert(id);
        }
    }

    fn index_refresh_stale(&self) {
        let stale: Vec<ObjectId> = {
            let mut slot = self.search_index.borrow_mut();
            match slot.as_mut() {
                Some(index) => index.stale.drain().collect(),
                None => Vec::new(),
            }
        };
        for id in stale {
            if let Ok(content) = self.read_document(id) {
                if let Some(index) = self.search_index.borrow_mut().as_mut() {
                    index.upsert(id, &content);
                }
            }
        }
    }

    fn index_remove(&self, id: ObjectId) {
        if let Some(index) = self.search_index.borrow_mut().as_mut() {
            index.remove(id);
        }
    }

    /// 标题 + 正文子串搜索（大小写不敏感），走倒排索引（手册第 35 章）：
    /// 索引只负责缩小候选集，最后逐篇精确校验，结果与全量扫描一致。
    pub fn search(&self, query: &str) -> Vec<SearchHit> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        self.ensure_index();
        self.index_refresh_stale();
        let query_tokens = tokenize(&q);
        let mut candidate_ids: std::collections::HashSet<ObjectId> = if query_tokens.is_empty() {
            // 纯标点查询没有词可查，退回全量扫描保证正确
            self.list_documents().iter().map(|d| d.object_id).collect()
        } else {
            let mut index = self.search_index.borrow_mut();
            let index = index.as_mut().expect("ensure_index 已构建");
            if index.dirty {
                index.dirty = false;
                self.persist_index(index);
            }
            index.candidates(&query_tokens).into_iter().collect()
        };
        // 标题命中不走正文索引，标题量小直接扫
        for doc in self.list_documents() {
            if doc.display_name.to_lowercase().contains(&q) {
                candidate_ids.insert(doc.object_id);
            }
        }
        // 只读候选文档做精确子串校验与计数，结果与全量扫描一致
        let mut hits = Vec::new();
        for doc in self.list_documents() {
            if !candidate_ids.contains(&doc.object_id) {
                continue;
            }
            let title_hit = doc.display_name.to_lowercase().contains(&q);
            let matches = self
                .read_document(doc.object_id)
                .map(|text| count_matches(&text, &q))
                .unwrap_or(0);
            if title_hit || matches > 0 {
                hits.push(SearchHit {
                    object_id: doc.object_id,
                    display_name: doc.display_name.clone(),
                    matches,
                });
            }
        }
        hits.sort_by(|a, b| {
            b.matches
                .cmp(&a.matches)
                .then(a.display_name.cmp(&b.display_name))
        });
        hits
    }

    /// 扫描 Documents 下的 `.md` 文件，把未登记的补进注册表。
    /// 返回新增数量；已有记录（含回收站）一律保留原身份。
    pub fn rebuild_registry(&mut self) -> Result<usize> {
        let docs_dir = self.root.join(DOCUMENTS_REL);
        let mut files = Vec::new();
        collect_markdown(&docs_dir, &mut files);
        let known: std::collections::HashSet<String> = self
            .objects
            .iter()
            .filter(|o| o.lifecycle_state == LifecycleState::Active)
            .map(|o| o.relative_path.clone())
            .collect();
        let mut added = 0;
        for abs in files {
            let rel = abs
                .strip_prefix(&self.root)
                .unwrap_or(&abs)
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            if known.contains(rel.as_str()) {
                continue;
            }
            let modified = std::fs::metadata(&abs)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or_else(now_secs);
            let display_name = abs
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "未命名".to_owned());
            self.objects.push(ObjectRecord {
                object_id: ObjectId::new(),
                object_type: ObjectType::DocumentMarkdown,
                schema_version: SCHEMA_VERSION,
                created_at: modified,
                modified_at: modified,
                display_name,
                relative_path: rel,
                workspace_id: self.meta.workspace_id.clone(),
                lifecycle_state: LifecycleState::Active,
                content_hash: None,
                file_size: None,
                mime_type: None,
            });
            added += 1;
        }
        // Assets 下已有但未登记的资源文件一并登记（注册表丢失修复，5.4.2）
        let assets_dir = self.root.join("Assets");
        let mut asset_files = Vec::new();
        collect_files(&assets_dir, &mut asset_files);
        let known: std::collections::HashSet<String> = self
            .objects
            .iter()
            .filter(|o| o.lifecycle_state == LifecycleState::Active)
            .map(|o| o.relative_path.clone())
            .collect();
        for abs in asset_files {
            let rel = abs
                .strip_prefix(&self.root)
                .unwrap_or(&abs)
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            if known.contains(&rel) {
                continue;
            }
            let Ok(data) = std::fs::read(&abs) else {
                continue;
            };
            let ext = abs
                .extension()
                .map(|e| e.to_string_lossy().into_owned())
                .unwrap_or_default();
            let (object_type, _dir, mime) = classify_asset(&ext);
            let now = now_secs();
            self.objects.push(ObjectRecord {
                object_id: ObjectId::new(),
                object_type,
                schema_version: SCHEMA_VERSION,
                created_at: now,
                modified_at: now,
                display_name: abs
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                relative_path: rel,
                workspace_id: self.meta.workspace_id.clone(),
                lifecycle_state: LifecycleState::Active,
                content_hash: Some(sha256_hex(&data)),
                file_size: Some(data.len() as u64),
                mime_type: Some(mime.to_owned()),
            });
            added += 1;
        }
        if added > 0 || !self.root.join(REGISTRY_REL).exists() {
            self.save_registry()?;
        }
        Ok(added)
    }
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn collect_markdown(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_markdown(&path, out);
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("md"))
        {
            out.push(path);
        }
    }
}

/// 资源导入结果。`deduplicated` 为 true 表示内容已存在、复用了已有资源
/// （手册 5.7.4 默认策略），没有再复制一份文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetImport {
    pub object_id: ObjectId,
    pub relative_path: String,
    pub deduplicated: bool,
}

/// 按扩展名分类：(对象类型, 存放目录, MIME)。手册 5.4.1 / 5.7.3。
fn classify_asset(ext: &str) -> (ObjectType, &'static str, &'static str) {
    match ext.to_ascii_lowercase().as_str() {
        "png" => (ObjectType::AssetImage, "Assets/Images", "image/png"),
        "jpg" | "jpeg" => (ObjectType::AssetImage, "Assets/Images", "image/jpeg"),
        "gif" => (ObjectType::AssetImage, "Assets/Images", "image/gif"),
        "webp" => (ObjectType::AssetImage, "Assets/Images", "image/webp"),
        "svg" => (ObjectType::AssetImage, "Assets/Images", "image/svg+xml"),
        "bmp" => (ObjectType::AssetImage, "Assets/Images", "image/bmp"),
        "mp3" => (ObjectType::AssetAudio, "Assets/Audio", "audio/mpeg"),
        "wav" => (ObjectType::AssetAudio, "Assets/Audio", "audio/wav"),
        "flac" => (ObjectType::AssetAudio, "Assets/Audio", "audio/flac"),
        "ogg" => (ObjectType::AssetAudio, "Assets/Audio", "audio/ogg"),
        "m4a" => (ObjectType::AssetAudio, "Assets/Audio", "audio/mp4"),
        "mp4" => (ObjectType::AssetVideo, "Assets/Video", "video/mp4"),
        "mov" => (ObjectType::AssetVideo, "Assets/Video", "video/quicktime"),
        "mkv" => (ObjectType::AssetVideo, "Assets/Video", "video/x-matroska"),
        "webm" => (ObjectType::AssetVideo, "Assets/Video", "video/webm"),
        "musicxml" | "mxl" => (
            ObjectType::MusicScore,
            "Assets/Scores",
            "application/vnd.recordare.musicxml+xml",
        ),
        "mid" | "midi" => (ObjectType::MusicScore, "Assets/Scores", "audio/midi"),
        "pdf" => (
            ObjectType::AssetAttachment,
            "Assets/Attachments",
            "application/pdf",
        ),
        _ => (
            ObjectType::AssetAttachment,
            "Assets/Attachments",
            "application/octet-stream",
        ),
    }
}

fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

impl Workspace {
    /// 导入一个资源文件（图片/音频/视频/乐谱/附件）。
    /// 按类型归档到 `Assets/` 对应目录，登记身份与内容哈希；
    /// 内容完全相同的文件默认复用已有资源，不重复占空间（5.7.4）；
    /// 同名但内容不同则自动加序号，绝不覆盖。
    pub fn import_asset(&mut self, source: &Path) -> Result<AssetImport> {
        let data = std::fs::read(source).map_err(io(source))?;
        let file_name = source
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .ok_or_else(|| WorkspaceError::InvalidTitle(source.display().to_string()))?;
        self.import_asset_bytes(&file_name, &data)
    }

    /// 从内存字节导入资源（粘贴图片等）：同内容去重、同名加后缀。
    pub fn import_asset_bytes(&mut self, file_name: &str, data: &[u8]) -> Result<AssetImport> {
        let source = Path::new(file_name);
        let hash = sha256_hex(&data);
        if let Some(existing) = self.objects.iter().find(|o| {
            o.lifecycle_state == LifecycleState::Active
                && o.content_hash.as_deref() == Some(hash.as_str())
        }) {
            return Ok(AssetImport {
                object_id: existing.object_id,
                relative_path: existing.relative_path.clone(),
                deduplicated: true,
            });
        }
        let file_name = file_name.to_string();
        let ext = source
            .extension()
            .map(|e| e.to_string_lossy().into_owned())
            .unwrap_or_default();
        let stem_raw = source
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "asset".to_owned());
        let stem = sanitize_title(&stem_raw).unwrap_or_else(|_| "asset".to_owned());
        let (object_type, dir_rel, mime) = classify_asset(&ext);
        let dir = self.root.join(dir_rel);
        std::fs::create_dir_all(&dir).map_err(io(&dir))?;
        let mut candidate = if ext.is_empty() {
            stem.clone()
        } else {
            format!("{stem}.{}", ext.to_ascii_lowercase())
        };
        let mut n = 2;
        while dir.join(&candidate).exists() {
            candidate = if ext.is_empty() {
                format!("{stem} ({n})")
            } else {
                format!("{stem} ({n}).{}", ext.to_ascii_lowercase())
            };
            n += 1;
        }
        let relative_path = format!("{dir_rel}/{candidate}");
        let abs = self.abs(&relative_path);
        eirvan_storage::atomic_write(&abs, data)?;
        let now = now_secs();
        let record = ObjectRecord {
            object_id: ObjectId::new(),
            object_type,
            schema_version: SCHEMA_VERSION,
            created_at: now,
            modified_at: now,
            display_name: file_name,
            relative_path: relative_path.clone(),
            workspace_id: self.meta.workspace_id.clone(),
            lifecycle_state: LifecycleState::Active,
            content_hash: Some(hash),
            file_size: Some(data.len() as u64),
            mime_type: Some(mime.to_owned()),
        };
        let id = record.object_id;
        self.objects.push(record);
        if let Err(e) = self.save_registry() {
            self.objects.retain(|o| o.object_id != id);
            let _ = std::fs::remove_file(&abs);
            return Err(e);
        }
        Ok(AssetImport {
            object_id: id,
            relative_path,
            deduplicated: false,
        })
    }

    pub fn list_assets(&self) -> Vec<&ObjectRecord> {
        let mut assets: Vec<_> = self
            .objects
            .iter()
            .filter(|o| {
                o.lifecycle_state == LifecycleState::Active
                    && o.object_type != ObjectType::DocumentMarkdown
            })
            .collect();
        assets.sort_by(|a, b| a.display_name.cmp(&b.display_name));
        assets
    }

    /// 哪些文档引用了这个资源（正文里出现其相对路径或文件名）。
    /// 删除资源前必须先查引用（手册 5.7.5），不能只看引用计数。
    pub fn asset_references(&self, id: ObjectId) -> Result<Vec<ObjectId>> {
        let record = self.record(id)?;
        let (rel, name) = (record.relative_path.clone(), record.display_name.clone());
        // 只写文件名的引用（如 ![[照片.png]]）仅在同名资源唯一时才算数，
        // 同名多个时无法确定指的是哪个，不冒认（与双链消歧同一原则）。
        let name_unique = self
            .list_assets()
            .iter()
            .filter(|a| a.display_name == name)
            .count()
            == 1;
        let mut out = Vec::new();
        for doc in self.list_documents() {
            if let Ok(content) = self.read_document(doc.object_id) {
                if content.contains(&rel) || (name_unique && content.contains(&name)) {
                    out.push(doc.object_id);
                }
            }
        }
        Ok(out)
    }

    /// 今日（北京时间）全空间净增字数（非空白字符）。
    /// 基线 = 每篇文档今日零点前的最后一个版本；今日新建的基线为 0。
    /// 删字会让它变小甚至为负，如实显示。
    pub fn written_today_chars(&self) -> i64 {
        self.written_since_days(0)
    }

    /// 最近 N+1 天（含今天）净增字数，基线为该时段零点前最后一版。
    pub fn written_since_days(&self, days_ago: i64) -> i64 {
        let day_start_ms = {
            let secs = now_secs() + 8 * 3600;
            ((secs.div_euclid(86400) - days_ago) * 86400 - 8 * 3600) * 1000
        } as u64;
        let mut total: i64 = 0;
        for doc in self.list_documents() {
            let current = self
                .read_document(doc.object_id)
                .map(|c| text_stats(&c).non_space_chars as i64)
                .unwrap_or(0);
            let baseline = self
                .history(doc.object_id)
                .unwrap_or_default()
                .iter()
                .filter(|v| v.ts < day_start_ms)
                .max_by_key(|v| v.ts)
                .and_then(|v| self.read_version(doc.object_id, v.ts).ok())
                .map(|c| text_stats(&c).non_space_chars as i64)
                .unwrap_or(0);
            total += current - baseline;
        }
        total
    }

    /// 连续写作天数（北京时间）：以时光机版本记录为准，
    /// 从今天（今天没写则从昨天）往前数连续有保存记录的天数。
    pub fn writing_streak_days(&self) -> usize {
        use std::collections::HashSet;
        let mut days: HashSet<i64> = HashSet::new();
        for doc in self.list_documents() {
            if let Ok(versions) = self.history(doc.object_id) {
                for v in versions {
                    days.insert(((v.ts / 1000) as i64 + 8 * 3600).div_euclid(86400));
                }
            }
        }
        let today = (now_secs() + 8 * 3600).div_euclid(86400);
        let mut day = if days.contains(&today) {
            today
        } else {
            today - 1
        };
        let mut streak = 0;
        while days.contains(&day) {
            streak += 1;
            day -= 1;
        }
        streak
    }

    /// 距上次备份多少天（从未备份返回 None）。
    pub fn days_since_backup(&self) -> Option<i64> {
        let text =
            std::fs::read_to_string(self.root.join(".eirvan/settings/last-backup.txt")).ok()?;
        let ts: i64 = text.trim().parse().ok()?;
        Some((now_secs() - ts).max(0) / 86400)
    }

    /// 导出纯文本到 Exports/<标题>.txt（去掉 Markdown 标记的粗略版）。
    pub fn export_txt(&self, id: ObjectId) -> Result<PathBuf> {
        let rec = self.record(id)?.clone();
        let content = self.read_document(id)?;
        let mut plain = String::new();
        let mut in_code = false;
        for line in content.lines() {
            let t = line.trim();
            if t.starts_with("```") {
                in_code = !in_code;
                continue;
            }
            if in_code {
                plain.push_str(line);
                plain.push('\n');
                continue;
            }
            let t = t.trim_start_matches('#').trim_start();
            let t = t.trim_start_matches("- [] ").trim_start_matches("- [x] ");
            plain.push_str(&t.replace("**", "").replace('`', ""));
            plain.push('\n');
        }
        let dir = self.root.join("Exports");
        std::fs::create_dir_all(&dir).map_err(io(&dir))?;
        let base = sanitize_title(&rec.display_name)?;
        let mut path = dir.join(format!("{base}.txt"));
        let mut n = 2;
        while path.exists() {
            path = dir.join(format!("{base} ({n}).txt"));
            n += 1;
        }
        eirvan_storage::atomic_write(&path, plain.as_bytes())?;
        Ok(path)
    }

    /// 与上一版本的行级差异文本（+ 新增行 / - 删除行），无上一版返回 None。
    pub fn diff_with_previous(&self, id: ObjectId) -> Result<Option<String>> {
        let versions = self.history(id)?;
        if versions.len() < 2 {
            return Ok(None);
        }
        let mut sorted = versions.clone();
        sorted.sort_by_key(|v| v.ts);
        let prev = self.read_version(id, sorted[sorted.len() - 2].ts)?;
        let current = self.read_document(id)?;
        Ok(Some(line_diff(&prev, &current)))
    }

    /// 回收站里有多少项（文档 + 已清理资源）。
    pub fn trash_count(&self) -> usize {
        self.objects
            .iter()
            .filter(|o| o.lifecycle_state == LifecycleState::Trashed)
            .count()
    }

    /// 清空回收站：真删回收站文档文件与已清理资源文件，并移除注册记录。
    /// 不可恢复；调用方应先确认。返回删除项数。
    pub fn empty_trash(&mut self) -> Result<usize> {
        let trashed: Vec<ObjectId> = self
            .objects
            .iter()
            .filter(|o| o.lifecycle_state == LifecycleState::Trashed)
            .map(|o| o.object_id)
            .collect();
        let trash_dir = self.root.join(TRASH_REL);
        for id in &trashed {
            let f = trash_dir.join(format!("{id}.md"));
            if f.exists() {
                std::fs::remove_file(&f).map_err(io(&f))?;
            }
        }
        let assets_dir = trash_dir.join("assets");
        if assets_dir.exists() {
            std::fs::remove_dir_all(&assets_dir).map_err(io(&assets_dir))?;
        }
        let n = trashed.len();
        self.objects
            .retain(|o| o.lifecycle_state != LifecycleState::Trashed);
        if n > 0 {
            self.save_registry()?;
        }
        Ok(n)
    }

    /// 永久删除回收站中的一篇（文件与注册记录一并移除，不可恢复）。
    pub fn delete_trashed(&mut self, id: ObjectId) -> Result<()> {
        let is_trashed = self
            .objects
            .iter()
            .any(|o| o.object_id == id && o.lifecycle_state == LifecycleState::Trashed);
        if !is_trashed {
            return Err(WorkspaceError::Invalid("该文档不在回收站".into()));
        }
        let f = self.root.join(TRASH_REL).join(format!("{id}.md"));
        if f.exists() {
            std::fs::remove_file(&f).map_err(io(&f))?;
        }
        self.objects.retain(|o| o.object_id != id);
        self.save_registry()
    }

    /// 清理孤立资源：文件移到 `.eirvan/trash/assets/`（不真删，可手动找回），
    /// 注册表标记为回收站状态。返回清理个数。被引用的资源绝不动。
    pub fn trash_orphan_assets(&mut self) -> Result<usize> {
        let orphans: Vec<(ObjectId, String, String)> = self
            .orphan_assets()
            .iter()
            .map(|a| (a.object_id, a.relative_path.clone(), a.display_name.clone()))
            .collect();
        let trash_dir = self.root.join(TRASH_REL).join("assets");
        std::fs::create_dir_all(&trash_dir).map_err(io(&trash_dir))?;
        let mut n = 0;
        for (id, rel, name) in orphans {
            let from = self.abs(&rel);
            let mut to = trash_dir.join(&name);
            let mut k = 2;
            while to.exists() {
                to = trash_dir.join(format!("{name} ({k})"));
                k += 1;
            }
            std::fs::rename(&from, &to).map_err(io(&from))?;
            let record = self.record_mut(id)?;
            record.lifecycle_state = LifecycleState::Trashed;
            record.modified_at = now_secs();
            n += 1;
        }
        if n > 0 {
            self.save_registry()?;
        }
        Ok(n)
    }

    /// 没有任何文档引用的资源（手册 5.7.6 孤立资源）。只列出，不自动删。
    pub fn orphan_assets(&self) -> Vec<&ObjectRecord> {
        self.list_assets()
            .into_iter()
            .filter(|a| {
                self.asset_references(a.object_id)
                    .map(|refs| refs.is_empty())
                    .unwrap_or(false)
            })
            .collect()
    }
}

/// 解析正文标签（手册 38.15/38.16）：`#工作`、`#工作/项目/EIRVAN` 层级标签，
/// 以及 YAML frontmatter 里的 `tags:`。标题行（`# 标题`）、网址片段
/// （`http://x#frag`）、代码块/行内代码里的 `#include` 都不算标签。
/// 简单行级差异：按行集合对比（重复行按出现次数计）。
pub fn line_diff(old: &str, new: &str) -> String {
    use std::collections::HashMap;
    let mut counts: HashMap<&str, i64> = HashMap::new();
    for line in old.lines() {
        *counts.entry(line).or_default() -= 1;
    }
    for line in new.lines() {
        *counts.entry(line).or_default() += 1;
    }
    let mut out = String::new();
    let (mut added, mut removed) = (0, 0);
    for line in new.lines() {
        if counts.get(line).copied().unwrap_or(0) > 0 {
            out.push_str(&format!("+ {line}\n"));
            *counts.get_mut(line).unwrap() -= 1;
            added += 1;
        }
    }
    for line in old.lines() {
        if counts.get(line).copied().unwrap_or(0) < 0 {
            out.push_str(&format!("- {line}\n"));
            *counts.get_mut(line).unwrap() += 1;
            removed += 1;
        }
    }
    if added == 0 && removed == 0 {
        return "与上一版无行级差异".to_owned();
    }
    format!("新增 {added} 行，删除 {removed} 行\n\n{out}")
}

/// 关系图谱数据：节点 (ID, 标题, 度数) 与边 (起点下标, 终点下标)。
pub type LinkGraph = (Vec<(ObjectId, String, usize)>, Vec<(usize, usize)>);

pub fn parse_tags(content: &str) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    let push = |tag: &str, tags: &mut Vec<String>| {
        let tag = tag.trim().trim_start_matches('#').trim();
        if !tag.is_empty() && !tags.iter().any(|t| t == tag) {
            tags.push(tag.to_owned());
        }
    };
    let mut lines = content.lines().peekable();
    // frontmatter
    if content.starts_with(
        "---
",
    ) || content.starts_with(
        "---
",
    ) {
        lines.next();
        let mut in_tags_list = false;
        for line in lines.by_ref() {
            if line.trim() == "---" {
                break;
            }
            let t = line.trim();
            if let Some(rest) = t.strip_prefix("tags:") {
                let rest = rest.trim();
                if rest.starts_with('[') {
                    for item in rest.trim_matches(['[', ']']).split(',') {
                        push(item.trim().trim_matches(['"', '\'']), &mut tags);
                    }
                    in_tags_list = false;
                } else if rest.is_empty() {
                    in_tags_list = true;
                } else {
                    push(rest.trim_matches(['"', '\'']), &mut tags);
                    in_tags_list = false;
                }
            } else if in_tags_list {
                if let Some(item) = t.strip_prefix("- ") {
                    push(item.trim().trim_matches(['"', '\'']), &mut tags);
                } else {
                    in_tags_list = false;
                }
            }
        }
    }
    let mut in_fence = false;
    for line in lines {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        // 行内代码段不解析
        for (i, segment) in line.split('`').enumerate() {
            if i % 2 == 1 {
                continue;
            }
            let chars: Vec<char> = segment.chars().collect();
            let mut idx = 0;
            while idx < chars.len() {
                if chars[idx] != '#' {
                    idx += 1;
                    continue;
                }
                let prev_ok = idx == 0
                    || !(chars[idx - 1].is_alphanumeric()
                        || chars[idx - 1] == '/'
                        || chars[idx - 1] == '#');
                let next_ok = chars
                    .get(idx + 1)
                    .is_some_and(|c| c.is_alphanumeric() || *c == '_');
                if !prev_ok || !next_ok {
                    idx += 1;
                    continue;
                }
                let mut end = idx + 1;
                while end < chars.len()
                    && (chars[end].is_alphanumeric() || matches!(chars[end], '_' | '-' | '/'))
                {
                    end += 1;
                }
                let raw: String = chars[idx + 1..end].iter().collect();
                let tag = raw.trim_end_matches(['/', '-']);
                // 纯数字（如 #123 期号）不算标签；层级每段不能为空
                if tag.chars().any(|c| !c.is_ascii_digit())
                    && tag.split('/').all(|seg| !seg.is_empty())
                {
                    push(tag, &mut tags);
                }
                idx = end;
            }
        }
    }
    tags
}

impl Workspace {
    pub fn document_tags(&self, id: ObjectId) -> Result<Vec<String>> {
        Ok(parse_tags(&self.read_document(id)?))
    }

    /// 全空间标签及使用文档数，按文档数降序。
    pub fn all_tags(&self) -> Vec<(String, usize)> {
        let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for doc in self.list_documents() {
            if let Ok(tags) = self.document_tags(doc.object_id) {
                for tag in tags {
                    *counts.entry(tag).or_default() += 1;
                }
            }
        }
        let mut out: Vec<_> = counts.into_iter().collect();
        out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        out
    }

    /// 带某标签的文档。`include_children` 为真时父标签包含子标签
    /// （查 `工作` 能找到 `#工作/项目`），这是默认推荐语义（38.16）。
    pub fn documents_with_tag(&self, tag: &str, include_children: bool) -> Vec<ObjectId> {
        let tag = tag.trim().trim_start_matches('#');
        self.list_documents()
            .iter()
            .filter(|doc| {
                self.document_tags(doc.object_id).is_ok_and(|tags| {
                    tags.iter().any(|t| {
                        t == tag
                            || (include_children
                                && t.strip_prefix(tag).is_some_and(|r| r.starts_with('/')))
                    })
                })
            })
            .map(|doc| doc.object_id)
            .collect()
    }

    /// 全空间重命名标签（含子标签前缀），逐篇保存并留历史版本，
    /// 返回改动的文档数。代码块里的同名文本不动。
    pub fn rename_tag(&mut self, old: &str, new: &str) -> Result<usize> {
        let old = old.trim().trim_start_matches('#').to_owned();
        let new = new.trim().trim_start_matches('#').to_owned();
        if old.is_empty() || new.is_empty() || old == new {
            return Ok(0);
        }
        let ids: Vec<ObjectId> = self.list_documents().iter().map(|d| d.object_id).collect();
        let mut changed = 0;
        for id in ids {
            let content = self.read_document(id)?;
            let rewritten = rewrite_tag(&content, &old, &new);
            if rewritten != content {
                self.save_document(id, &rewritten)?;
                changed += 1;
            }
        }
        Ok(changed)
    }
}

fn rewrite_tag(content: &str, old: &str, new: &str) -> String {
    let mut out = String::with_capacity(content.len());
    let mut in_fence = false;
    for line in content.split_inclusive('\n') {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            out.push_str(line);
            continue;
        }
        if in_fence {
            out.push_str(line);
            continue;
        }
        for (i, segment) in line.split('`').enumerate() {
            if i > 0 {
                out.push('`');
            }
            if i % 2 == 1 {
                out.push_str(segment);
                continue;
            }
            // 只替换完整的标签 token：#old 或 #old/子级
            let mut rest = segment;
            loop {
                let Some(pos) = rest.find('#') else {
                    out.push_str(rest);
                    break;
                };
                let after = &rest[pos + 1..];
                let token_len = after
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '/'))
                    .map(|c| c.len_utf8())
                    .sum::<usize>();
                let token = &after[..token_len];
                let prev_ok = pos == 0
                    || !rest[..pos]
                        .chars()
                        .last()
                        .is_some_and(|c| c.is_alphanumeric() || c == '/' || c == '#');
                if prev_ok
                    && (token == old || token.strip_prefix(old).is_some_and(|r| r.starts_with('/')))
                {
                    out.push_str(&rest[..pos]);
                    out.push('#');
                    out.push_str(new);
                    out.push_str(&token[old.len()..]);
                } else {
                    out.push_str(&rest[..pos + 1 + token_len]);
                }
                rest = &after[token_len..];
            }
        }
    }
    out
}

/// 完整备份报告（手册 34.5/34.11）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupReport {
    pub path: PathBuf,
    pub files: usize,
    pub bytes: u64,
}

/// 备份校验结果：只有全部通过才算 Valid（34.11.2）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyReport {
    pub valid: bool,
    pub files_checked: usize,
    pub issues: Vec<String>,
}

fn hash_file(path: &Path) -> Result<String> {
    use std::io::Read;
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn collect_backup_files(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let rel = path.strip_prefix(root).unwrap().to_path_buf();
        // 缓存/索引/日志可重建，不进备份（34.3 数据分类）
        if rel.starts_with(".eirvan/cache")
            || rel.starts_with(".eirvan/indexes")
            || rel.starts_with(".eirvan/logs")
        {
            continue;
        }
        if path.is_dir() {
            collect_backup_files(root, &path, out)?;
        } else {
            out.push(rel);
        }
    }
    Ok(())
}

impl Workspace {
    /// 完整备份（34.5）：文档、资源、历史、回收站、注册表与元数据全量复制，
    /// 生成带 SHA-256 清单的备份集，复制后立即校验，校验不过不算成功。
    /// 先写临时目录再改名，中途断电不会留下半成品冒充备份。
    /// 全空间待办汇总：所有 `- [ ]` / `- [x]` 行（跳过代码块），
    /// 未完成在前。返回（文档ID, 文档名, 行号0起, 文本, 是否完成）。
    pub fn all_tasks(&self) -> Vec<(ObjectId, String, usize, String, bool)> {
        let mut out = Vec::new();
        for doc in self.list_documents() {
            let Ok(content) = self.read_document(doc.object_id) else {
                continue;
            };
            let mut in_code = false;
            for (i, line) in content.lines().enumerate() {
                let t = line.trim_start();
                if t.starts_with("```") {
                    in_code = !in_code;
                    continue;
                }
                if in_code {
                    continue;
                }
                for (mark, done) in [
                    ("- [ ] ", false),
                    ("- [] ", false),
                    ("* [] ", false),
                    ("- [x] ", true),
                    ("- [X] ", true),
                    ("* [ ] ", false),
                    ("* [x] ", true),
                ] {
                    if let Some(rest) = t.strip_prefix(mark) {
                        out.push((
                            doc.object_id,
                            doc.display_name.clone(),
                            i,
                            rest.trim().to_owned(),
                            done,
                        ));
                    }
                }
            }
        }
        out.sort_by_key(|t| t.4);
        out
    }

    /// 切换某行待办的勾选状态，写回原文（进时光机）。
    pub fn toggle_task(&mut self, id: ObjectId, line_index: usize) -> Result<bool> {
        let content = self.read_document(id)?;
        let line = content
            .lines()
            .nth(line_index)
            .ok_or_else(|| WorkspaceError::Invalid("行号超出范围".into()))?;
        let (from, to, now_done) = if line.contains("- [ ]") {
            ("- [ ]", "- [x]", true)
        } else if line.contains("- [x]") || line.contains("- [X]") {
            (
                if line.contains("- [x]") {
                    "- [x]"
                } else {
                    "- [X]"
                },
                "- [ ]",
                false,
            )
        } else if line.contains("* [ ]") {
            ("* [ ]", "* [x]", true)
        } else if line.contains("* [x]") {
            ("* [x]", "* [ ]", false)
        } else {
            return Err(WorkspaceError::Invalid("该行不是待办".into()));
        };
        let new_line = line.replacen(from, to, 1);
        let new_content = replace_line(&content, line_index, &new_line)
            .ok_or_else(|| WorkspaceError::Invalid("行号超出范围".into()))?;
        self.save_document(id, &new_content)?;
        Ok(now_done)
    }

    /// 复制文档：新对象 ID、标题加「副本」后缀（重名自动加序号），
    /// 内容相同，历史从新文档自己的初始版本开始。
    pub fn duplicate_document(&mut self, id: ObjectId) -> Result<ObjectId> {
        let title = self.record(id)?.display_name.clone();
        let content = self.read_document(id)?;
        self.create_document(&format!("{title} 副本"), &content)
    }

    /// 导入 Markdown 文件夹：递归收集 .md/.markdown，标题取文件名，
    /// 同名同内容跳过（重复导入不产生副本），同名不同内容加序号。
    /// 跳过隐藏目录与 .eirvan。返回 (导入数, 跳过数)。
    /// B1 旧数据保全导入落位：按扫描清单暂存校验后原子落位，
    /// 无损项进 Documents/，需转换/保全项归档登记；落位后重建注册表
    /// 使导入文档立即可见。源目录只读，重复导入幂等。
    pub fn import_legacy(&mut self, scan: &LegacyScanReport) -> Result<LegacyImportReport> {
        let mut report = import_legacy_workspace(scan, &self.root)?;
        self.rebuild_registry()?;
        self.search_index.borrow_mut().take();
        // B1 第三步：需转换项转换落位（便条/参考资料/history/设置），
        // 原归档保留，转换失败显式并入报告。
        let docs: Vec<legacy_convert::DocRef> = self
            .list_documents()
            .iter()
            .map(|d| legacy_convert::DocRef {
                id: d.object_id.to_string(),
                relative_path: d.relative_path.clone(),
                display_name: d.display_name.clone(),
            })
            .collect();
        let converted = legacy_convert::convert_legacy_items(scan, &self.root, &docs);
        if !converted.is_empty() {
            report.entries.extend(converted);
            let stamp = report.imported_at;
            legacy_import::write_import_report(&mut report, &self.root, stamp);
        }
        Ok(report)
    }

    /// 已转换的旧页边便条（导入时从 .inkwell/notes.json 转换）。
    pub fn legacy_notes(&self) -> Vec<ConvertedNote> {
        legacy_convert::converted_notes(&self.root)
    }

    /// 已转换的旧参考资料（导入时从 .inkwell/refs.json 转换）。
    pub fn legacy_refs(&self) -> Vec<ConvertedRef> {
        legacy_convert::converted_refs(&self.root)
    }

    /// 旧便条/参考资料渲染文本（UI 预览与 CLI 共用）。
    pub fn legacy_notes_report(&self) -> String {
        let notes = self.legacy_notes();
        let refs = self.legacy_refs();
        let mut out = format!(
            "# 旧 Flowriter 便条与参考资料（已转换）\n\n页边便条 {} 条，参考资料 {} 条。\n\n## 页边便条\n\n",
            notes.len(),
            refs.len()
        );
        if notes.is_empty() {
            out.push_str("无。\n");
        }
        for n in &notes {
            out.push_str(&format!(
                "- [{}] {}{}（{}）\n",
                n.document,
                if n.quote.is_empty() {
                    String::new()
                } else {
                    format!("「{}」", n.quote)
                },
                n.text,
                if n.done { "已完成" } else { "未完成" }
            ));
        }
        out.push_str("\n## 参考资料\n\n");
        if refs.is_empty() {
            out.push_str("无。\n");
        }
        for r in &refs {
            out.push_str(&format!(
                "- [{}] {}{}{}\n  {}\n",
                r.document,
                r.title,
                if r.source.is_empty() { "" } else { " · " },
                r.source,
                r.body
            ));
        }
        out
    }

    /// 按导入报告 JSON 撤销一批旧导入（含转换落位回滚）；
    /// report 为 None 时撤销最近一次导入。返回（已撤销数, 保留数）。
    pub fn undo_legacy_import(&mut self, report_json: Option<&Path>) -> Result<(usize, usize)> {
        let path = match report_json {
            Some(p) => p.to_path_buf(),
            None => {
                let dir = self.root.join(".eirvan/legacy-import-reports");
                let mut reports: Vec<PathBuf> = fs::read_dir(&dir)
                    .map(|rd| {
                        rd.flatten()
                            .map(|e| e.path())
                            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
                            .collect()
                    })
                    .unwrap_or_default();
                reports.sort();
                reports
                    .pop()
                    .ok_or_else(|| WorkspaceError::Invalid("没有可撤销的旧导入记录".into()))?
            }
        };
        let result = undo_legacy_import(&self.root, &path)?;
        self.rebuild_registry()?;
        self.search_index.borrow_mut().take();
        Ok(result)
    }

    pub fn import_markdown_dir(&mut self, dir: &Path) -> Result<(usize, usize)> {
        if !dir.is_dir() {
            return Err(WorkspaceError::Invalid(format!(
                "不是文件夹：{}",
                dir.display()
            )));
        }
        let mut files = Vec::new();
        collect_markdown_files(dir, &mut files);
        files.sort();
        let mut imported = 0;
        let mut skipped = 0;
        for path in files {
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                skipped += 1;
                continue;
            };
            let Ok(content) = std::fs::read_to_string(&path) else {
                skipped += 1;
                continue;
            };
            let duplicate = self.list_documents().iter().any(|d| {
                d.display_name == stem
                    && self
                        .read_document(d.object_id)
                        .map(|c| c == content)
                        .unwrap_or(false)
            });
            if duplicate {
                skipped += 1;
                continue;
            }
            match self.create_document(stem, &content) {
                Ok(_) => imported += 1,
                Err(_) => skipped += 1,
            }
        }
        Ok((imported, skipped))
    }

    /// 关系图谱数据：节点（ID, 标题, 度数）与边（源下标, 目标下标）。
    /// 只含能唯一解析的双链；自环与重复边去掉。节点按度数降序。
    pub fn link_graph(&self) -> LinkGraph {
        let docs = self.list_documents();
        let index: std::collections::HashMap<ObjectId, usize> = docs
            .iter()
            .enumerate()
            .map(|(i, d)| (d.object_id, i))
            .collect();
        let mut edges: Vec<(usize, usize)> = Vec::new();
        let mut degree = vec![0usize; docs.len()];
        for (i, doc) in docs.iter().enumerate() {
            if let Ok(links) = self.outgoing_links(doc.object_id) {
                for link in links {
                    if let Some(target) = link.target_id {
                        if let Some(&j) = index.get(&target) {
                            if i != j && !edges.contains(&(i, j)) {
                                edges.push((i, j));
                                degree[i] += 1;
                                degree[j] += 1;
                            }
                        }
                    }
                }
            }
        }
        let mut order: Vec<usize> = (0..docs.len()).collect();
        order.sort_by_key(|&i| std::cmp::Reverse(degree[i]));
        let remap: std::collections::HashMap<usize, usize> = order
            .iter()
            .enumerate()
            .map(|(new, &old)| (old, new))
            .collect();
        let nodes = order
            .iter()
            .map(|&i| (docs[i].object_id, docs[i].display_name.clone(), degree[i]))
            .collect();
        let edges = edges
            .into_iter()
            .map(|(a, b)| (remap[&a], remap[&b]))
            .collect();
        (nodes, edges)
    }

    /// 全文替换预览：(命中文档数, 命中处数)，只数正文不改文件。
    pub fn preview_replace(&self, from: &str) -> (usize, usize) {
        if from.is_empty() {
            return (0, 0);
        }
        let mut docs = 0;
        let mut hits = 0;
        for doc in self.list_documents() {
            if let Ok(content) = self.read_document(doc.object_id) {
                let n = content.matches(from).count();
                if n > 0 {
                    docs += 1;
                    hits += n;
                }
            }
        }
        (docs, hits)
    }

    /// 全空间全文替换：逐篇走正常保存（旧版进时光机，可回滚）。
    /// 返回 (改动文档数, 替换处数)。
    pub fn replace_all(&mut self, from: &str, to: &str) -> Result<(usize, usize)> {
        if from.is_empty() || from == to {
            return Ok((0, 0));
        }
        let ids: Vec<ObjectId> = self.list_documents().iter().map(|d| d.object_id).collect();
        let mut docs = 0;
        let mut hits = 0;
        for id in ids {
            let content = self.read_document(id)?;
            let n = content.matches(from).count();
            if n > 0 {
                self.save_document(id, &content.replace(from, to))?;
                docs += 1;
                hits += n;
            }
        }
        Ok((docs, hits))
    }

    /// 全部模板：内置 + 工作空间 Templates/ 目录下的 .md 文件（同名时用户模板优先）。
    pub fn list_templates(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        let dir = self.root.join("Templates");
        if let Ok(entries) = std::fs::read_dir(&dir) {
            let mut files: Vec<_> = entries.flatten().map(|e| e.path()).collect();
            files.sort();
            for path in files {
                if path.extension().and_then(|e| e.to_str()) == Some("md") {
                    if let (Some(stem), Ok(content)) = (
                        path.file_stem().and_then(|s| s.to_str()),
                        std::fs::read_to_string(&path),
                    ) {
                        out.push((stem.to_owned(), content));
                    }
                }
            }
        }
        for (name, content) in builtin_templates() {
            if !out.iter().any(|(n, _)| n == name) {
                out.push((name.to_owned(), content.to_owned()));
            }
        }
        out
    }

    /// 按模板新建文档，标题为空时用「模板名 日期」。
    pub fn create_from_template(&mut self, template_name: &str, title: &str) -> Result<ObjectId> {
        let templates = self.list_templates();
        let (_, content) = templates
            .iter()
            .find(|(n, _)| n == template_name)
            .ok_or_else(|| WorkspaceError::Invalid(format!("模板不存在：{template_name}")))?;
        let title = if title.trim().is_empty() {
            format!("{template_name} {}", today_beijing())
        } else {
            title.trim().to_owned()
        };
        let rendered = render_template(content, &title);
        self.create_document(&title, &rendered)
    }

    /// 导出文档为独立 HTML 到 Exports/，同名自动加序号不覆盖。
    pub fn export_html(&self, id: ObjectId) -> Result<PathBuf> {
        let record = self.record(id)?.clone();
        let content = self.read_document(id)?;
        let html = markdown_to_html(&record.display_name, &content);
        let dir = self.root.join("Exports");
        std::fs::create_dir_all(&dir).map_err(io(&dir))?;
        let stem = sanitize_title(&record.display_name).unwrap_or_else(|_| "导出".to_owned());
        let mut path = dir.join(format!("{stem}.html"));
        let mut n = 2;
        while path.exists() {
            path = dir.join(format!("{stem} ({n}).html"));
            n += 1;
        }
        eirvan_storage::atomic_write(&path, html.as_bytes())?;
        Ok(path)
    }

    /// 导出全部文档为 HTML 并生成目录页 index.html。
    /// 同名文档在本次导出内加序号；重复导出覆盖同名文件（整站刷新）。
    pub fn export_all_html(&self) -> Result<(usize, PathBuf)> {
        self.export_docs_html(self.list_documents(), "Exports", "EIRVAN 导出目录")
    }

    /// 按标签导出 HTML 包到 `Exports/tag-<标签>/`（含子标签），带目录页。
    pub fn export_tag_html(&self, tag: &str) -> Result<(usize, PathBuf)> {
        let ids = self.documents_with_tag(tag, true);
        let docs: Vec<&ObjectRecord> = self
            .list_documents()
            .into_iter()
            .filter(|d| ids.contains(&d.object_id))
            .collect();
        let clean = tag.trim().trim_start_matches('#');
        let sub = format!(
            "Exports/tag-{}",
            sanitize_title(&clean.replace('/', "-")).unwrap_or_else(|_| "tag".to_owned())
        );
        self.export_docs_html(docs, &sub, &format!("标签 #{clean}"))
    }

    /// 健康检查汇总文本。

    /// 插件发现与 Manifest 验证（手册 20.4）：扫描工作空间 Plugins/*/eirvan.plugin.json，
    /// 校验 schema_version、插件 ID、语义化版本、API 版本与权限声明。
    /// 未通过验证的插件标记 valid=false 并给出原因，绝不启动。
    pub fn list_plugins(&self) -> Vec<PluginInfo> {
        let disabled: std::collections::HashSet<String> =
            std::fs::read_to_string(self.root.join(".eirvan/settings/plugins-disabled.txt"))
                .map(|t| {
                    t.lines()
                        .map(|l| l.trim().to_string())
                        .filter(|l| !l.is_empty())
                        .collect()
                })
                .unwrap_or_default();
        let dir = self.root.join("Plugins");
        let mut out = Vec::new();
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return out;
        };
        let mut dirs: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        for d in dirs {
            let manifest = d.join("eirvan.plugin.json");
            let folder = d
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let mut info = PluginInfo {
                id: String::new(),
                name: folder.clone(),
                version: String::new(),
                author: String::new(),
                permissions: Vec::new(),
                commands: Vec::new(),
                valid: false,
                error: String::new(),
                folder,
                enabled: true,
            };
            let raw = match std::fs::read_to_string(&manifest) {
                Ok(r) => r,
                Err(_) => {
                    info.error = "缺少 eirvan.plugin.json".into();
                    out.push(info);
                    continue;
                }
            };
            let v: serde_json::Value = match serde_json::from_str(&raw) {
                Ok(v) => v,
                Err(e) => {
                    info.error = format!("Manifest JSON 无效：{e}");
                    out.push(info);
                    continue;
                }
            };
            let get = |path: &[&str]| -> String {
                let mut cur = &v;
                for k in path {
                    cur = &cur[*k];
                }
                cur.as_str().unwrap_or_default().to_string()
            };
            info.id = get(&["plugin", "id"]);
            let name = get(&["plugin", "name"]);
            if !name.is_empty() {
                info.name = name;
            }
            info.version = get(&["plugin", "version"]);
            info.author = get(&["plugin", "author"]);
            if let Some(arr) = v["permissions"].as_array() {
                info.permissions = arr
                    .iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .collect();
            }
            if let Some(arr) = v["contributions"]["commands"].as_array() {
                info.commands = arr
                    .iter()
                    .filter_map(|x| {
                        x.as_str()
                            .map(|s| s.to_string())
                            .or_else(|| x["id"].as_str().map(|s| s.to_string()))
                    })
                    .collect();
            }
            let mut problems: Vec<String> = Vec::new();
            if v["schema_version"].as_u64() != Some(1) {
                problems.push("schema_version 不是 1".into());
            }
            if info.id.is_empty() || !info.id.contains('.') {
                problems.push("插件 ID 缺失或不是反向域名形式".into());
            }
            let ver_ok = {
                let parts: Vec<&str> = info.version.split('.').collect();
                parts.len() == 3 && parts.iter().all(|p| p.parse::<u64>().is_ok())
            };
            if !ver_ok {
                problems.push("版本号不是 MAJOR.MINOR.PATCH".into());
            }
            let api_ok = v["compatibility"]["api_versions"]
                .as_array()
                .map(|a| a.iter().any(|x| x.as_str() == Some("1")))
                .unwrap_or(false);
            if !api_ok {
                problems.push("API 版本不兼容（需要 1）".into());
            }
            if info.permissions.iter().any(|p| p == "*" || p == "all") {
                problems.push("权限声明过宽（不允许 * / all）".into());
            }
            if problems.is_empty() {
                info.valid = true;
            } else {
                info.error = problems.join("；");
            }
            info.enabled = info.valid && !disabled.contains(&info.id);
            out.push(info);
        }
        out
    }

    /// 插件启用/禁用（手册 20.5 生命周期 Disabled）：状态存
    /// .eirvan/settings/plugins-disabled.txt（每行一个插件 ID）。返回切换后是否启用。
    pub fn set_plugin_enabled(&self, id: &str, enabled: bool) -> Result<bool> {
        let path = self.root.join(".eirvan/settings/plugins-disabled.txt");
        let mut set: std::collections::BTreeSet<String> = std::fs::read_to_string(&path)
            .map(|t| {
                t.lines()
                    .map(|l| l.trim().to_string())
                    .filter(|l| !l.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        if enabled {
            set.remove(id);
        } else {
            set.insert(id.to_string());
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| WorkspaceError::Io {
                path: parent.to_path_buf(),
                source: e,
            })?;
        }
        let body = set.iter().cloned().collect::<Vec<_>>().join("\n");
        eirvan_storage::atomic_write(&path, body.as_bytes())?;
        Ok(enabled)
    }

    /// 生成示例插件（手册 20.4 格式）：Plugins/demo/eirvan.plugin.json + README.md。
    /// 已存在则拒绝覆盖。返回插件目录。
    pub fn create_sample_plugin(&self) -> Result<PathBuf> {
        let dir = self.root.join("Plugins/demo");
        if dir.join("eirvan.plugin.json").exists() {
            return Err(WorkspaceError::Invalid(
                "示例插件已存在（Plugins/demo），不覆盖".into(),
            ));
        }
        std::fs::create_dir_all(&dir).map_err(|e| WorkspaceError::Io {
            path: dir.clone(),
            source: e,
        })?;
        let manifest = r#"{
    "schema_version": 1,
    "plugin": {
        "id": "com.example.demo",
        "name": "Demo Plugin",
        "version": "1.0.0",
        "description": "Example extension",
        "author": "Example Developer",
        "license": "MIT"
    },
    "compatibility": {
        "eirvan_min_version": "1.0.0",
        "eirvan_max_version": null,
        "api_versions": ["1"]
    },
    "runtime": {
        "type": "wasm",
        "entry": "plugin.wasm"
    },
    "permissions": ["documents.read"],
    "contributions": {
        "commands": [{"id": "demo.hello", "title": "打个招呼"}],
        "panels": [],
        "menus": [],
        "providers": [],
        "importers": [],
        "exporters": []
    }
}
"#;
        eirvan_storage::atomic_write(&dir.join("eirvan.plugin.json"), manifest.as_bytes())?;
        let readme = "# Demo Plugin\n\n这是 EIRVAN 示例插件，格式见手册 20.4。\n\n- 改 `eirvan.plugin.json` 里的 id/name/version/author/permissions/contributions。\n- 插件 ID 用反向域名，全局唯一，安装后不要随意改。\n- 版本用语义化版本 MAJOR.MINOR.PATCH。\n- 权限只声明真正需要的，不允许 * / all。\n- 命令在 WASM 沙箱里执行：plugin.wasm 或 plugin.wat 里与命令 ID 同名的导出函数（无参、返回 i32），可用 env.host_log(ptr,len) 输出日志。\n";
        eirvan_storage::atomic_write(&dir.join("README.md"), readme.as_bytes())?;
        let wat = r#"(module
  (import "env" "host_log" (func $log (param i32 i32)))
  (import "env" "doc_len" (func $doc_len (result i32)))
  (memory (export "memory") 1)
  (data (i32.const 0) "Hello from Demo Plugin")
  (func (export "demo.hello") (result i32)
    (call $log (i32.const 0) (i32.const 22))
    (call $doc_len)))
"#;
        eirvan_storage::atomic_write(&dir.join("plugin.wat"), wat.as_bytes())?;
        Ok(dir)
    }

    /// 插件的 WASM 入口文件（plugin.wasm 优先，其次 plugin.wat）。
    pub fn plugin_wasm_path(&self, plugin_id: &str) -> Option<PathBuf> {
        let plugin = self
            .list_plugins()
            .into_iter()
            .find(|p| p.id == plugin_id && p.valid && p.enabled)?;
        for name in ["plugin.wasm", "plugin.wat"] {
            let path = self.root.join("Plugins").join(&plugin.folder).join(name);
            if path.exists() {
                return Some(path);
            }
        }
        None
    }

    /// 插件命令注册表（手册 20.4 contributions.commands）：只汇总已启用且
    /// 验证通过的插件声明的命令。返回 (命令ID, 插件ID, 插件名)，按命令ID排序；
    /// 同名命令冲突时保留先到者，后到者不注册。
    pub fn plugin_commands(&self) -> Vec<(String, String, String)> {
        if !self.feature_enabled("plugins") {
            return Vec::new();
        }
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for p in self.list_plugins() {
            if !p.valid || !p.enabled {
                continue;
            }
            for cmd in &p.commands {
                if seen.insert(cmd.clone()) {
                    out.push((cmd.clone(), p.id.clone(), p.name.clone()));
                }
            }
        }
        out.sort();
        out
    }

    /// 插件权限清单（手册 3.26/20.4 权限声明）：只汇总已启用且验证通过的
    /// 插件声明的权限。返回 (权限, 插件ID, 插件名)，按权限排序。
    /// 插件市场清单：Plugins/catalog.json（本地），标记是否已安装
    pub fn plugin_catalog(&self) -> Vec<(String, String, String, String, bool)> {
        let installed: std::collections::HashSet<String> =
            self.list_plugins().iter().map(|p| p.id.clone()).collect();
        let Ok(text) = std::fs::read_to_string(self.root.join("Plugins/catalog.json")) else {
            return Vec::new();
        };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if let Some(arr) = v.as_array() {
            for item in arr {
                let id = item["id"].as_str().unwrap_or("").to_string();
                if id.is_empty() {
                    continue;
                }
                out.push((
                    id.clone(),
                    item["name"].as_str().unwrap_or("").to_string(),
                    item["version"].as_str().unwrap_or("").to_string(),
                    item["description"].as_str().unwrap_or("").to_string(),
                    installed.contains(&id),
                ));
            }
        }
        out
    }

    pub fn plugin_permissions(&self) -> Vec<(String, String, String)> {
        let mut out = Vec::new();
        for p in self.list_plugins() {
            if !p.valid || !p.enabled {
                continue;
            }
            for perm in &p.permissions {
                out.push((perm.clone(), p.id.clone(), p.name.clone()));
            }
        }
        out.sort();
        out.dedup();
        out
    }

    /// 插件卸载（手册 3.26：卸载不能自动删除用户内容）：把插件文件夹移入
    /// .eirvan/trash/plugins/（同名加后缀），不直接删除，可手动找回。
    /// 同时清掉禁用名单里的记录。返回移入后的路径。
    pub fn uninstall_plugin(&self, id: &str) -> Result<PathBuf> {
        let info = self
            .list_plugins()
            .into_iter()
            .find(|p| p.id == id)
            .ok_or_else(|| WorkspaceError::Invalid(format!("找不到插件 {id}")))?;
        let src = self.root.join("Plugins").join(&info.folder);
        let trash = self.root.join(".eirvan/trash/plugins");
        std::fs::create_dir_all(&trash).map_err(|e| WorkspaceError::Io {
            path: trash.clone(),
            source: e,
        })?;
        let mut dest = trash.join(&info.folder);
        let mut k = 2;
        while dest.exists() {
            dest = trash.join(format!("{} ({k})", info.folder));
            k += 1;
        }
        std::fs::rename(&src, &dest).map_err(|e| WorkspaceError::Io {
            path: src.clone(),
            source: e,
        })?;
        let _ = self.set_plugin_enabled(id, true);
        Ok(dest)
    }

    /// 公告读取（手册 22.3 公告对象模型）：扫描工作空间 Announcements/*.json，
    /// 每文件一条公告（id/revision/title/summary/body/category/severity/
    /// published_at/expires_at，时间戳为秒）。过期公告不展示；按严重等级
    /// Critical>Important>Notice>Info、发布时间新到旧排序。坏文件跳过。
    /// 远程配置：工作空间 config.json 的 features 开关（默认全开）
    pub fn feature_enabled(&self, name: &str) -> bool {
        let Ok(text) = std::fs::read_to_string(self.root.join("config.json")) else {
            return true;
        };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
            return true;
        };
        v["features"][name].as_bool().unwrap_or(true)
    }

    pub fn list_announcements(&self) -> Vec<Announcement> {
        if !self.feature_enabled("announcements") {
            return Vec::new();
        }
        let read_set: std::collections::HashSet<String> =
            std::fs::read_to_string(self.root.join(".eirvan/settings/announcements-read.txt"))
                .map(|t| {
                    t.lines()
                        .map(|l| l.trim().to_string())
                        .filter(|l| !l.is_empty())
                        .collect()
                })
                .unwrap_or_default();
        let trusted_key =
            std::fs::read_to_string(self.root.join(".eirvan/settings/announcement-pubkey.txt"))
                .ok()
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty());
        let dir = self.root.join("Announcements");
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return Vec::new();
        };
        let now = now_secs();
        let mut out = Vec::new();
        for e in entries.flatten() {
            let path = e.path();
            if path.extension().map(|x| x != "json").unwrap_or(true) {
                continue;
            }
            let Ok(raw) = std::fs::read_to_string(&path) else {
                continue;
            };
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) else {
                continue;
            };
            let get = |k: &str| v[k].as_str().unwrap_or_default().to_string();
            let id = get("id");
            let title = get("title");
            if id.is_empty() || title.is_empty() {
                continue;
            }
            if let Some(exp) = v["expires_at"].as_i64() {
                if exp > 0 && exp < now {
                    continue;
                }
            }
            let ann = Announcement {
                id,
                revision: v["revision"].as_u64().unwrap_or(1),
                title,
                summary: get("summary"),
                body: get("body"),
                category: {
                    let c = get("category");
                    if c.is_empty() {
                        "产品公告".into()
                    } else {
                        c
                    }
                },
                severity: {
                    let sev = get("severity");
                    if ["Info", "Notice", "Important", "Critical"].contains(&sev.as_str()) {
                        sev
                    } else {
                        "Info".into()
                    }
                },
                published_at: v["published_at"].as_i64().unwrap_or(0),
                read: read_set.contains(&format!(
                    "{}@{}",
                    v["id"].as_str().unwrap_or_default(),
                    v["revision"].as_u64().unwrap_or(1)
                )),
                signed: None,
            };
            let signature = get("signature");
            let signed = match (&trusted_key, signature.is_empty()) {
                (None, true) => None,
                (None, false) => Some(false),
                (Some(_), true) => Some(false),
                (Some(key), false) => Some(verify_announcement(
                    key,
                    &announcement_payload(
                        &ann.id,
                        ann.revision,
                        &ann.title,
                        &ann.summary,
                        &ann.body,
                        ann.published_at,
                    ),
                    &signature,
                )),
            };
            // 已配置可信公钥时，未签名/签名无效的公告直接拒绝展示（防篡改）
            if trusted_key.is_some() && signed != Some(true) {
                continue;
            }
            // 灰度发布：rollout 百分比，按 工作空间ID+公告ID 哈希分桶
            let rollout = v["rollout"].as_u64().unwrap_or(100).min(100);
            if rollout < 100 {
                let bucket = {
                    let h = sha256_hex(format!("{}:{}", self.meta.workspace_id, ann.id).as_bytes());
                    u64::from_str_radix(&h[..8], 16).unwrap_or(0) % 100
                };
                if bucket >= rollout {
                    continue;
                }
            }
            out.push(Announcement { signed, ..ann });
        }
        let rank = |sev: &str| match sev {
            "Critical" => 3,
            "Important" => 2,
            "Notice" => 1,
            _ => 0,
        };
        out.sort_by(|a, b| {
            a.read
                .cmp(&b.read)
                .then(rank(&b.severity).cmp(&rank(&a.severity)))
                .then(b.published_at.cmp(&a.published_at))
        });
        out
    }

    /// 公告标记已读（手册 22 章通知状态）：把当前全部公告的 id@revision 写入
    /// .eirvan/settings/announcements-read.txt。新 revision 会重新变未读。
    /// 返回本次新标记的条数。
    pub fn mark_announcements_read(&self) -> Result<usize> {
        let path = self.root.join(".eirvan/settings/announcements-read.txt");
        let mut set: std::collections::BTreeSet<String> = std::fs::read_to_string(&path)
            .map(|t| {
                t.lines()
                    .map(|l| l.trim().to_string())
                    .filter(|l| !l.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let before = set.len();
        for a in self.list_announcements() {
            set.insert(format!("{}@{}", a.id, a.revision));
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| WorkspaceError::Io {
                path: parent.to_path_buf(),
                source: e,
            })?;
        }
        let body = set.iter().cloned().collect::<Vec<_>>().join("\n");
        eirvan_storage::atomic_write(&path, body.as_bytes())?;
        Ok(set.len() - before)
    }

    /// 未读公告条数（启动提醒用）。
    pub fn unread_announcements_count(&self) -> usize {
        self.list_announcements().iter().filter(|a| !a.read).count()
    }

    /// 生成示例公告（手册 22.3 格式）：Announcements/welcome.json，已存在不覆盖。
    pub fn create_sample_announcement(&self) -> Result<PathBuf> {
        let dir = self.root.join("Announcements");
        let path = dir.join("welcome.json");
        if path.exists() {
            return Err(WorkspaceError::Invalid(
                "示例公告已存在（Announcements/welcome.json），不覆盖".into(),
            ));
        }
        std::fs::create_dir_all(&dir).map_err(|e| WorkspaceError::Io {
            path: dir.clone(),
            source: e,
        })?;
        let body = format!(
            r#"{{
    "id": "welcome",
    "revision": 1,
    "title": "欢迎使用 EIRVAN",
    "summary": "这是一条示例公告，照着改即可",
    "body": "公告文件放在工作空间 Announcements/ 文件夹，每文件一条。severity 可选 Info/Notice/Important/Critical，category 可选产品公告/版本公告/功能公告/维护公告/安全公告/活动公告/教程公告/服务公告。expires_at 过期后自动隐藏。公告只展示文本，不执行其中任何脚本。",
    "category": "产品公告",
    "severity": "Notice",
    "published_at": {},
    "expires_at": null
}}
"#,
            now_secs()
        );
        eirvan_storage::atomic_write(&path, body.as_bytes())?;
        Ok(path)
    }

    /// 代码块执行开关（安全止血）：默认关闭。当前执行是宿主子进程、
    /// 无操作系统级隔离，开启等于允许文档里的 Python/JS 以当前用户
    /// 权限运行；必须由用户在设置里显式开启，状态存
    /// `.eirvan/settings/code-execution.txt`（内容为 on 才算开启）。
    pub fn code_execution_enabled(&self) -> bool {
        std::fs::read_to_string(self.root.join(".eirvan/settings/code-execution.txt"))
            .map(|v| v.trim() == "on")
            .unwrap_or(false)
    }

    /// 设置代码块执行开关，返回设置后的状态。
    pub fn set_code_execution_enabled(&self, enabled: bool) -> Result<bool> {
        let dir = self.root.join(".eirvan/settings");
        std::fs::create_dir_all(&dir).map_err(io(&dir))?;
        let path = dir.join("code-execution.txt");
        std::fs::write(&path, if enabled { "on" } else { "off" }).map_err(io(&path))?;
        Ok(enabled)
    }

    /// 运行代码块的函数层守卫：开关关闭时直接拒绝，不启动任何子进程。
    /// UI 入口提示只是第一层，这里是第二层，任何调用方都绕不过。
    pub fn run_code_block(&self, lang: &str, code: &str) -> std::result::Result<String, String> {
        if !self.code_execution_enabled() {
            return Err("代码执行已关闭（默认关闭）：当前执行无操作系统级隔离，\
                 请先在「设置」里显式开启「代码块执行」再运行。"
                .to_string());
        }
        run_code(lang, code)
    }

    /// 更新检查（手册第 23 章 / 33.12.2 更新清单）：读工作空间
    /// Updates/latest.json（version/notes/download_url/sha256/platform），
    /// 与当前版本做语义化版本比较。只提示，不自动下载安装。
    /// 安全止血：清单必须能用可信公钥验签通过才提示更新，
    /// 未签名/无可信公钥/签名无效一律不提示（fail-closed）。
    pub fn check_update(&self) -> UpdateInfo {
        if !self.feature_enabled("updates") {
            return UpdateInfo {
                current: CURRENT_VERSION.to_string(),
                latest: CURRENT_VERSION.to_string(),
                has_update: false,
                notes: String::new(),
                download_url: String::new(),
                error: "更新检查已被远程配置关闭".to_string(),
                signed: None,
            };
        }
        let mut info = UpdateInfo {
            current: CURRENT_VERSION.into(),
            latest: String::new(),
            has_update: false,
            notes: String::new(),
            download_url: String::new(),
            error: String::new(),
            signed: None,
        };
        let path = self.root.join("Updates/latest.json");
        let raw = match std::fs::read_to_string(&path) {
            Ok(r) => r,
            Err(_) => {
                info.error = "没有本地更新清单（Updates/latest.json）".into();
                return info;
            }
        };
        let v: serde_json::Value = match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(e) => {
                info.error = format!("更新清单 JSON 无效：{e}");
                return info;
            }
        };
        info.latest = v["version"].as_str().unwrap_or_default().to_string();
        info.notes = v["notes"].as_str().unwrap_or_default().to_string();
        info.download_url = v["download_url"].as_str().unwrap_or_default().to_string();
        let parse = |s: &str| -> Option<(u64, u64, u64)> {
            let parts: Vec<&str> = s.trim().trim_start_matches('v').split('.').collect();
            if parts.len() != 3 {
                return None;
            }
            Some((
                parts[0].parse().ok()?,
                parts[1].parse().ok()?,
                parts[2].parse().ok()?,
            ))
        };
        match (parse(&info.latest), parse(CURRENT_VERSION)) {
            (Some(latest), Some(current)) => info.has_update = latest > current,
            _ => info.error = "清单版本号不是 MAJOR.MINOR.PATCH".into(),
        }
        let signature = v["signature"].as_str().unwrap_or_default();
        let trusted_key =
            std::fs::read_to_string(self.root.join(".eirvan/settings/update-pubkey.txt"))
                .ok()
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty());
        info.signed = match (&trusted_key, signature.is_empty()) {
            (None, true) => None,
            (None, false) => Some(false),
            (Some(_), true) => Some(false),
            (Some(key), false) => Some(verify_announcement(
                key,
                &update_payload(
                    &info.latest,
                    &info.notes,
                    &info.download_url,
                    v["sha256"].as_str().unwrap_or_default(),
                ),
                signature,
            )),
        };
        // 更新灰度：rollout 百分比，按 工作空间ID+版本 分桶
        let rollout = v["rollout"].as_u64().unwrap_or(100).min(100);
        if rollout < 100 && info.has_update {
            let h =
                sha256_hex(format!("{}:update:{}", self.meta.workspace_id, info.latest).as_bytes());
            let bucket = u64::from_str_radix(&h[..8], 16).unwrap_or(0) % 100;
            if bucket >= rollout {
                info.has_update = false;
                if info.error.is_empty() {
                    info.error = format!(
                        "新版本 {} 灰度发布中（{rollout}%），本工作空间暂未轮到",
                        info.latest
                    );
                }
            }
        }
        // 安全止血（fail-closed）：验签不通过就不提示更新。
        // 没有可信公钥时无法验签，同样不提示，避免伪造清单
        // 诱导用户去下载来路不明的安装包。
        if info.signed != Some(true) {
            info.has_update = false;
            if info.error.is_empty() {
                info.error = if trusted_key.is_none() {
                    "更新清单未验签（未配置可信公钥 .eirvan/settings/update-pubkey.txt），已拒绝提示更新".into()
                } else {
                    "更新清单签名无效或未签名，已拒绝（防伪造更新）".into()
                };
            }
        }
        info
    }

    /// 关于信息：版本、工作空间路径与各类对象数量、数据目录说明。
    pub fn about_report(&self) -> String {
        let (docs, assets, chars) = self.workspace_stats();
        let plugins = self.list_plugins();
        let enabled = plugins.iter().filter(|p| p.enabled).count();
        let announcements = self.list_announcements();
        let unread = announcements.iter().filter(|a| !a.read).count();
        format!(
            "# 关于 EIRVAN\n\n版本 {CURRENT_VERSION}（Rust + Slint 原生界面，无 WebView）\n工作空间：{}\n\n文档 {docs} 篇 · 资源 {assets} 个 · 全文 {chars} 字\n插件 {} 个（已启用 {enabled}）· 公告 {} 条（未读 {unread}）\n回收站 {} 篇\n\n数据目录：Documents/ 文档（普通 .md 文件）· Assets/ 资源 · Templates/ 用户模板 · Plugins/ 插件 · Announcements/ 公告 · Updates/ 更新清单 · Exports/ 导出 · .eirvan/ 内部数据（历史版本/回收站/设置/索引，可重建的缓存不在备份内）\n\n详细说明见仓库 docs/USAGE.md；顶栏「帮助」或 Ctrl+? 看快捷键。",
            self.root.display(),
            plugins.len(),
            announcements.len(),
            self.trash_count(),
        )
    }

    /// 文档代码块清单（手册第 19 章代码运行系统第一步）：只识别不执行。
    /// 返回 (语言, 起始行(1-based), 行数, 首行预览)。
    pub fn code_blocks(&self, id: ObjectId) -> Result<Vec<(String, usize, usize, String)>> {
        let content = self.read_document(id)?;
        Ok(parse_code_blocks(&content))
    }

    /// 全空间代码块统计：按语言汇总 (语言, 块数, 总行数)，块数降序。
    pub fn code_stats(&self) -> Vec<(String, usize, usize)> {
        let mut map: std::collections::HashMap<String, (usize, usize)> =
            std::collections::HashMap::new();
        for doc in self.list_documents() {
            if let Ok(content) = self.read_document(doc.object_id) {
                for (lang, _, lines, _) in parse_code_blocks(&content) {
                    let key = if lang.is_empty() {
                        "无语言".to_string()
                    } else {
                        lang
                    };
                    let e = map.entry(key).or_default();
                    e.0 += 1;
                    e.1 += lines;
                }
            }
        }
        let mut out: Vec<(String, usize, usize)> =
            map.into_iter().map(|(k, (b, l))| (k, b, l)).collect();
        out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        out
    }

    /// 便携包清单（手册安装章节第一步）：版本 + 文档/资源文件清单
    /// （相对路径/大小/SHA-256）写到 Exports/portable-manifest.json。
    /// 返回 (路径, 文件数)。
    pub fn portable_manifest(&self) -> Result<(PathBuf, usize)> {
        let mut files = Vec::new();
        let mut add = |rel: &str| -> Result<()> {
            let full = self.root.join(rel);
            if let Ok(meta) = std::fs::metadata(&full) {
                files.push(serde_json::json!({
                    "path": rel,
                    "size": meta.len(),
                    "sha256": hash_file(&full)?,
                }));
            }
            Ok(())
        };
        for doc in self.list_documents() {
            add(&doc.relative_path.clone())?;
        }
        for asset in self.list_assets() {
            add(&asset.relative_path.clone())?;
        }
        let manifest = serde_json::json!({
            "schema_version": 1,
            "product": "EIRVAN",
            "version": CURRENT_VERSION,
            "generated_at": now_secs(),
            "workspace": self.root.display().to_string(),
            "files": files,
        });
        let dir = self.root.join("Exports");
        std::fs::create_dir_all(&dir).map_err(|e| WorkspaceError::Io {
            path: dir.clone(),
            source: e,
        })?;
        let path = dir.join("portable-manifest.json");
        let count = manifest["files"].as_array().map(|a| a.len()).unwrap_or(0);
        eirvan_storage::atomic_write(
            &path,
            serde_json::to_string_pretty(&manifest)
                .unwrap_or_default()
                .as_bytes(),
        )?;
        Ok((path, count))
    }

    /// 便携包打包：文档+资源+清单打成 zip（stored 无压缩，标准格式）
    /// 写到 Exports/eirvan-portable-<日期>.zip，返回 (路径, 文件数)。
    pub fn portable_zip(&self) -> Result<(PathBuf, usize)> {
        fn crc32(data: &[u8]) -> u32 {
            let mut crc = 0xFFFF_FFFFu32;
            for &b in data {
                crc ^= b as u32;
                for _ in 0..8 {
                    crc = if crc & 1 != 0 {
                        (crc >> 1) ^ 0xEDB8_8320
                    } else {
                        crc >> 1
                    };
                }
            }
            !crc
        }
        let (manifest_path, _) = self.portable_manifest()?;
        let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
        for doc in self.list_documents() {
            if let Ok(data) = std::fs::read(self.root.join(&doc.relative_path)) {
                entries.push((doc.relative_path.replace('\\', "/"), data));
            }
        }
        for asset in self.list_assets() {
            if let Ok(data) = std::fs::read(self.root.join(&asset.relative_path)) {
                entries.push((asset.relative_path.replace('\\', "/"), data));
            }
        }
        if let Ok(data) = std::fs::read(&manifest_path) {
            entries.push(("portable-manifest.json".into(), data));
        }
        let mut zip: Vec<u8> = Vec::new();
        let mut central: Vec<u8> = Vec::new();
        for (name, data) in &entries {
            let offset = zip.len() as u32;
            let crc = crc32(data);
            let name_b = name.as_bytes();
            let size = data.len() as u32;
            // local file header
            zip.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            zip.extend_from_slice(&20u16.to_le_bytes()); // version needed
            zip.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 flag
            zip.extend_from_slice(&0u16.to_le_bytes()); // stored
            zip.extend_from_slice(&0u16.to_le_bytes()); // time
            zip.extend_from_slice(&0x21u16.to_le_bytes()); // date 1980-01-01
            zip.extend_from_slice(&crc.to_le_bytes());
            zip.extend_from_slice(&size.to_le_bytes());
            zip.extend_from_slice(&size.to_le_bytes());
            zip.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
            zip.extend_from_slice(&0u16.to_le_bytes());
            zip.extend_from_slice(name_b);
            zip.extend_from_slice(data);
            // central directory
            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0x0800u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0x21u16.to_le_bytes());
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&size.to_le_bytes());
            central.extend_from_slice(&size.to_le_bytes());
            central.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes()); // extra
            central.extend_from_slice(&0u16.to_le_bytes()); // comment
            central.extend_from_slice(&0u16.to_le_bytes()); // disk
            central.extend_from_slice(&0u16.to_le_bytes()); // int attr
            central.extend_from_slice(&0u32.to_le_bytes()); // ext attr
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name_b);
        }
        let central_offset = zip.len() as u32;
        zip.extend_from_slice(&central);
        zip.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        zip.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        zip.extend_from_slice(&(central.len() as u32).to_le_bytes());
        zip.extend_from_slice(&central_offset.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        let dir = self.root.join("Exports");
        std::fs::create_dir_all(&dir).map_err(|e| WorkspaceError::Io {
            path: dir.clone(),
            source: e,
        })?;
        let path = dir.join(format!("eirvan-portable-{}.zip", today_beijing()));
        eirvan_storage::atomic_write(&path, &zip)?;
        Ok((path, entries.len()))
    }

    pub fn doctor_report(&self) -> String {
        let (docs, assets, chars) = self.workspace_stats();
        format!(
            "文档 {docs} 篇 · 资源 {assets} 个 · 共 {chars} 字\n\
             重复文档 {} 组\n失效引用 {} 处\n空文档 {} 篇\n\
             孤立文档 {} 篇\n未解析链接 {} 条\n未引用资源 {} 个\n\
             未完成待办 {} 项\n回收站 {} 项\n距上次备份 {}\n",
            self.duplicate_documents().len(),
            self.broken_asset_refs().len(),
            self.empty_documents().len(),
            self.orphan_documents().len(),
            self.unresolved_links().len(),
            self.orphan_assets().len(),
            self.all_tasks().iter().filter(|t| !t.4).count(),
            self.trash_count(),
            match self.days_since_backup() {
                None => "从未备份".to_owned(),
                Some(d) => format!("{d} 天"),
            }
        )
    }

    /// 导出未完成待办到 Exports/tasks.md，返回 (项数, 路径)。
    pub fn export_open_tasks(&self) -> Result<(usize, PathBuf)> {
        let open: Vec<String> = self
            .all_tasks()
            .into_iter()
            .filter(|t| !t.4)
            .map(|t| format!("- [ ] {}（{}）", t.3, t.1))
            .collect();
        let dir = self.root.join("Exports");
        std::fs::create_dir_all(&dir).map_err(io(&dir))?;
        let path = dir.join("tasks.md");
        let body = format!("# 未完成待办\n\n{}\n", open.join("\n"));
        eirvan_storage::atomic_write(&path, body.as_bytes())?;
        Ok((open.len(), path))
    }

    /// 内容完全相同的文档分组（每组标题列表）。
    pub fn duplicate_documents(&self) -> Vec<Vec<String>> {
        use std::collections::HashMap;
        let mut by_content: HashMap<String, Vec<String>> = HashMap::new();
        for doc in self.list_documents() {
            if let Ok(content) = self.read_document(doc.object_id) {
                if !content.trim().is_empty() {
                    by_content
                        .entry(content)
                        .or_default()
                        .push(doc.display_name.clone());
                }
            }
        }
        let mut groups: Vec<Vec<String>> =
            by_content.into_values().filter(|g| g.len() > 1).collect();
        groups.sort();
        groups
    }

    /// 失效资源引用：正文引用了 Assets/... 但文件不存在（文档名, 引用路径）。
    pub fn broken_asset_refs(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for doc in self.list_documents() {
            let Ok(content) = self.read_document(doc.object_id) else {
                continue;
            };
            for part in content.split("](").skip(1) {
                if let Some(end) = part.find(')') {
                    let target = part[..end].trim();
                    if target.starts_with("Assets/") && !self.root.join(target).exists() {
                        out.push((doc.display_name.clone(), target.to_owned()));
                    }
                }
            }
        }
        out.sort();
        out.dedup();
        out
    }

    /// 空文档（正文为空或只有标题）标题列表。
    pub fn empty_documents(&self) -> Vec<String> {
        self.list_documents()
            .iter()
            .filter(|doc| {
                self.read_document(doc.object_id)
                    .map(|c| {
                        c.lines().all(|l| {
                            let t = l.trim();
                            t.is_empty() || t.starts_with('#')
                        })
                    })
                    .unwrap_or(false)
            })
            .map(|doc| doc.display_name.clone())
            .collect()
    }

    /// 把空文档移入回收站，返回篇数。
    pub fn trash_empty_documents(&mut self) -> Result<usize> {
        let names = self.empty_documents();
        let ids: Vec<ObjectId> = self
            .list_documents()
            .iter()
            .filter(|d| names.contains(&d.display_name))
            .map(|d| d.object_id)
            .collect();
        let n = ids.len();
        for id in ids {
            self.trash_document(id)?;
        }
        Ok(n)
    }

    /// 合并两篇为新文档（原文档保留），返回新 ID。
    pub fn merge_documents(&mut self, a: ObjectId, b: ObjectId) -> Result<ObjectId> {
        let ra = self.record(a)?.clone();
        let rb = self.record(b)?.clone();
        let content = format!(
            "# {} + {}\n\n{}\n\n---\n\n{}\n",
            ra.display_name,
            rb.display_name,
            self.read_document(a)?.trim_end(),
            self.read_document(b)?.trim_end()
        );
        self.create_document(
            &format!("{} + {}", ra.display_name, rb.display_name),
            &content,
        )
    }

    /// 按二级标题拆分：每节建新文档（原文档保留），返回新 ID 列表。
    pub fn split_by_headings(&mut self, id: ObjectId) -> Result<Vec<ObjectId>> {
        let content = self.read_document(id)?;
        let mut sections: Vec<(String, String)> = Vec::new();
        let mut current: Option<(String, String)> = None;
        for line in content.lines() {
            if let Some(title) = line.strip_prefix("## ") {
                if let Some(sec) = current.take() {
                    sections.push(sec);
                }
                current = Some((title.trim().to_owned(), format!("# {}\n", title.trim())));
            } else if let Some((_, body)) = &mut current {
                body.push_str(line);
                body.push('\n');
            }
        }
        if let Some(sec) = current.take() {
            sections.push(sec);
        }
        let mut ids = Vec::new();
        for (title, body) in sections {
            ids.push(self.create_document(&title, &body)?);
        }
        Ok(ids)
    }

    /// 孤立文档：既没有出链也没有入链（已解析）的文档标题。
    pub fn orphan_documents(&self) -> Vec<String> {
        let (nodes, edges) = self.link_graph();
        let mut linked = std::collections::HashSet::new();
        for (a, b) in &edges {
            linked.insert(*a);
            linked.insert(*b);
        }
        nodes
            .iter()
            .enumerate()
            .filter(|(i, _)| !linked.contains(i))
            .map(|(_, (_, name, _))| name.clone())
            .collect()
    }

    /// 链接最热榜：按入链数从多到少（标题, 入链数）。
    pub fn hot_documents(&self, limit: usize) -> Vec<(String, usize)> {
        let (nodes, edges) = self.link_graph();
        let mut inbound = vec![0usize; nodes.len()];
        for (_, b) in &edges {
            inbound[*b] += 1;
        }
        let mut out: Vec<(String, usize)> = nodes
            .iter()
            .enumerate()
            .filter(|(i, _)| inbound[*i] > 0)
            .map(|(i, (_, name, _))| (name.clone(), inbound[i]))
            .collect();
        out.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        out.truncate(limit);
        out
    }

    /// 生成本周周记文档（同名自动加序号），返回新文档 ID。
    pub fn create_weekly_review(&mut self) -> Result<ObjectId> {
        let today = today_beijing();
        let week_ago = now_secs() - 6 * 86400;
        let mut changed: Vec<String> = self
            .list_documents()
            .iter()
            .filter(|d| d.modified_at >= week_ago)
            .map(|d| format!("- [[{}]]", d.display_name))
            .collect();
        changed.sort();
        let open_tasks = self.all_tasks().iter().filter(|t| !t.4).count();
        let content = format!(
            "# 周记 {today}\n\n## 本周数据\n\n- 最近 7 天净增 {} 字\n- 连续写作 {} 天\n- 未完成待办 {} 项\n\n## 本周改动\n\n{}\n\n## 复盘\n\n\n#周记\n",
            self.written_since_days(6),
            self.writing_streak_days(),
            open_tasks,
            if changed.is_empty() { "- （无）".to_owned() } else { changed.join("\n") }
        );
        self.create_document(&format!("周记 {today}"), &content)
    }

    /// 导出收藏文档为 HTML 包到 `Exports/favorites/`（读设置里的收藏列表）。
    pub fn export_favorites_html(&self) -> Result<(usize, PathBuf)> {
        let fav_file = self.root.join(".eirvan/settings/favorites.txt");
        let ids: Vec<ObjectId> = std::fs::read_to_string(&fav_file)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.trim().parse().ok())
            .collect();
        let docs: Vec<&ObjectRecord> = self
            .list_documents()
            .into_iter()
            .filter(|d| ids.contains(&d.object_id))
            .collect();
        self.export_docs_html(docs, "Exports/favorites", "收藏")
    }

    /// 恢复回收站全部文档，返回篇数。
    pub fn restore_all_trashed(&mut self) -> Result<usize> {
        let ids: Vec<ObjectId> = self.list_trashed().iter().map(|r| r.object_id).collect();
        let n = ids.len();
        for id in ids {
            self.restore_document(id)?;
        }
        Ok(n)
    }

    fn export_docs_html(
        &self,
        docs: Vec<&ObjectRecord>,
        sub: &str,
        title: &str,
    ) -> Result<(usize, PathBuf)> {
        let dir = self.root.join(sub);
        std::fs::create_dir_all(&dir).map_err(io(&dir))?;
        let mut used: std::collections::HashSet<String> = Default::default();
        let mut links = String::new();
        for doc in &docs {
            let content = self.read_document(doc.object_id)?;
            let html = markdown_to_html(&doc.display_name, &content);
            let stem = sanitize_title(&doc.display_name).unwrap_or_else(|_| "导出".to_owned());
            let mut name = format!("{stem}.html");
            let mut n = 2;
            while used.contains(&name) || name == "index.html" {
                name = format!("{stem} ({n}).html");
                n += 1;
            }
            used.insert(name.clone());
            eirvan_storage::atomic_write(&dir.join(&name), html.as_bytes())?;
            links.push_str(&format!(
                "<li><a href=\"{}\">{}</a></li>\n",
                escape_html(&name),
                escape_html(&doc.display_name)
            ));
        }
        let index = format!(
            "<!DOCTYPE html>\n<html lang=\"zh-CN\"><head><meta charset=\"utf-8\">\
<title>{title}</title></head><body><h1>{title}</h1>\
<p>共 {} 篇文档</p><ul>\n{links}</ul></body></html>\n",
            docs.len()
        );
        let index_path = dir.join("index.html");
        eirvan_storage::atomic_write(&index_path, index.as_bytes())?;
        Ok((docs.len(), index_path))
    }

    /// 全空间统计：(文档数, 资源数, 全部文档去空白总字数)。
    /// 会逐篇读文档，大空间请按需调用，不要放在编辑热路径上。
    pub fn workspace_stats(&self) -> (usize, usize, usize) {
        let docs = self.list_documents();
        let total: usize = docs
            .iter()
            .filter_map(|d| self.read_document(d.object_id).ok())
            .map(|c| text_stats(&c).non_space_chars)
            .sum();
        (docs.len(), self.list_assets().len(), total)
    }

    pub fn backup_to(&self, dest: &Path) -> Result<BackupReport> {
        if dest.exists()
            && fs::read_dir(dest)
                .map(|mut d| d.next().is_some())
                .unwrap_or(false)
        {
            return Err(WorkspaceError::Invalid(format!(
                "备份目标已存在且非空：{}",
                dest.display()
            )));
        }
        let mut files = Vec::new();
        collect_backup_files(&self.root, &self.root, &mut files)?;
        files.sort();

        let tmp = dest.with_extension("tmp-backup");
        if tmp.exists() {
            fs::remove_dir_all(&tmp)?;
        }
        let mut entries = Vec::new();
        let mut total_bytes = 0u64;
        for rel in &files {
            let src = self.root.join(rel);
            let dst = tmp.join(rel);
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&src, &dst)?;
            let size = fs::metadata(&dst)?.len();
            total_bytes += size;
            entries.push(serde_json::json!({
                "path": rel.to_string_lossy().replace('\\', "/"),
                "size": size,
                "sha256": hash_file(&dst)?,
            }));
        }
        let files_json = serde_json::to_string(&entries).unwrap();
        let manifest = serde_json::json!({
            "schema_version": 1,
            "backup_id": ObjectId::new().to_string(),
            "workspace_id": self.meta.workspace_id.to_string(),
            "workspace_name": self.meta.name,
            "created_at_ms": now_secs() * 1000,
            "backup_type": "full",
            "files": entries,
            "integrity": {
                "algorithm": "sha256",
                "manifest_hash": format!("{:x}", Sha256::digest(files_json.as_bytes())),
            },
        });
        fs::create_dir_all(&tmp)?;
        eirvan_storage::atomic_write(
            &tmp.join("backup-manifest.json"),
            serde_json::to_string_pretty(&manifest).unwrap().as_bytes(),
        )?;
        // 校验通过才落位（34.11：只有通过完整性检查才能标记 Valid）
        let report = verify_backup(&tmp)?;
        if !report.valid {
            let _ = fs::remove_dir_all(&tmp);
            return Err(WorkspaceError::Invalid(format!(
                "备份校验失败，已丢弃：{}",
                report.issues.join("；")
            )));
        }
        if dest.exists() {
            fs::remove_dir_all(dest)?;
        }
        fs::rename(&tmp, dest)?;
        // 记下最近备份时间，供过期提醒
        let settings = self.root.join(".eirvan/settings");
        let _ = fs::create_dir_all(&settings);
        let _ = fs::write(settings.join("last-backup.txt"), now_secs().to_string());
        Ok(BackupReport {
            path: dest.to_path_buf(),
            files: files.len(),
            bytes: total_bytes,
        })
    }
}

/// 校验备份集（34.11.1）：清单哈希、每个文件存在/大小/SHA-256。
pub fn verify_backup(dir: &Path) -> Result<VerifyReport> {
    let manifest_path = dir.join("backup-manifest.json");
    let raw = fs::read_to_string(&manifest_path).map_err(|_| {
        WorkspaceError::Invalid(format!("不是 EIRVAN 备份目录（缺清单）：{}", dir.display()))
    })?;
    let manifest: serde_json::Value = serde_json::from_str(&raw)
        .map_err(|e| WorkspaceError::Invalid(format!("备份清单损坏：{e}")))?;
    let mut issues = Vec::new();
    let files = manifest["files"].as_array().cloned().unwrap_or_default();
    let files_json = serde_json::to_string(&files).unwrap();
    let expect = format!("{:x}", Sha256::digest(files_json.as_bytes()));
    if manifest["integrity"]["manifest_hash"].as_str() != Some(expect.as_str()) {
        issues.push("清单哈希不匹配（清单被改动）".to_owned());
    }
    for entry in &files {
        let rel = entry["path"].as_str().unwrap_or_default();
        // 防路径穿越：清单里的路径不许跳出备份目录
        if rel.contains("..") || rel.starts_with('/') {
            issues.push(format!("非法路径：{rel}"));
            continue;
        }
        let path = dir.join(rel);
        match fs::metadata(&path) {
            Err(_) => issues.push(format!("文件缺失：{rel}")),
            Ok(meta) => {
                if meta.len() != entry["size"].as_u64().unwrap_or(0) {
                    issues.push(format!("大小不匹配：{rel}"));
                } else if hash_file(&path).ok().as_deref() != entry["sha256"].as_str() {
                    issues.push(format!("哈希不匹配（内容损坏）：{rel}"));
                }
            }
        }
    }
    Ok(VerifyReport {
        valid: issues.is_empty(),
        files_checked: files.len(),
        issues,
    })
}

/// 从备份恢复整个工作空间（34.12 迁移恢复）：先校验，损坏的备份拒绝恢复；
/// 目标必须不存在或为空，绝不覆盖已有数据。
pub fn restore_backup(backup_dir: &Path, target: &Path) -> Result<BackupReport> {
    let report = verify_backup(backup_dir)?;
    if !report.valid {
        return Err(WorkspaceError::Invalid(format!(
            "备份损坏，拒绝恢复：{}",
            report.issues.join("；")
        )));
    }
    if target.exists()
        && fs::read_dir(target)
            .map(|mut d| d.next().is_some())
            .unwrap_or(false)
    {
        return Err(WorkspaceError::Invalid(format!(
            "恢复目标已存在且非空，拒绝覆盖：{}",
            target.display()
        )));
    }
    let manifest: serde_json::Value = serde_json::from_str(&fs::read_to_string(
        backup_dir.join("backup-manifest.json"),
    )?)
    .map_err(|e| WorkspaceError::Invalid(e.to_string()))?;
    let mut bytes = 0u64;
    let mut count = 0usize;
    for entry in manifest["files"].as_array().cloned().unwrap_or_default() {
        let rel = entry["path"].as_str().unwrap_or_default();
        let dst = target.join(rel);
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        bytes += fs::copy(backup_dir.join(rel), &dst)?;
        count += 1;
    }
    // 恢复后能正常打开才算完成
    Workspace::open(target)?;
    Ok(BackupReport {
        path: target.to_path_buf(),
        files: count,
        bytes,
    })
}

/// 文档大纲中的一个标题。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heading {
    pub level: u8,
    pub text: String,
    /// 1 起的行号
    pub line: usize,
}

/// 提取 Markdown 大纲：ATX 标题（`#` 到 `######`），跳过代码块与
/// frontmatter，去掉行尾 `#` 和行内强调/代码标记。
pub fn parse_outline(content: &str) -> Vec<Heading> {
    let mut out = Vec::new();
    let mut in_fence = false;
    let mut in_frontmatter = content.starts_with("---\n") || content.starts_with("---\r\n");
    for (i, raw_line) in content.lines().enumerate() {
        let line = raw_line.trim_end();
        if in_frontmatter {
            if i > 0 && line.trim() == "---" {
                in_frontmatter = false;
            }
            continue;
        }
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        // 最多 3 个前导空格（CommonMark）
        if line.len() - trimmed.len() > 3 {
            continue;
        }
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        if hashes == 0 || hashes > 6 {
            continue;
        }
        let rest = &trimmed[hashes..];
        if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
            continue; // #标签 不是标题
        }
        let text = rest
            .trim()
            .trim_end_matches('#')
            .trim()
            .replace("**", "")
            .replace("__", "")
            .replace('`', "");
        if !text.is_empty() {
            out.push(Heading {
                level: hashes as u8,
                text,
                line: i + 1,
            });
        }
    }
    out
}

impl Workspace {
    pub fn document_outline(&self, id: ObjectId) -> Result<Vec<Heading>> {
        Ok(parse_outline(&self.read_document(id)?))
    }
}

/// 整数键快速哈希（FxHash 思路），分词判重用，避免 SipHash 开销。
#[derive(Default)]
struct FastHasher(u64);

impl std::hash::Hasher for FastHasher {
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0.rotate_left(5) ^ u64::from(b)).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
        }
    }
    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

/// 全文搜索分词（手册第 35 章）：英文/数字按词，中文按单字+双字组合，
/// 这样搜「性能」能靠双字词直接定位，搜单字也能命中。
pub fn tokenize(text: &str) -> std::collections::HashSet<String> {
    let mut tokens = std::collections::HashSet::new();
    let mut word = String::new();
    let mut prev_cjk: Option<char> = None;
    // 中文单字/双字先用整数编码判重，重复出现不分配字符串（大文件性能）
    let mut seen_cjk: std::collections::HashSet<u64, std::hash::BuildHasherDefault<FastHasher>> =
        std::collections::HashSet::default();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            word.push(ch.to_ascii_lowercase());
            prev_cjk = None;
        } else if ('\u{4e00}'..='\u{9fff}').contains(&ch) || ('\u{3400}'..='\u{4dbf}').contains(&ch)
        {
            if !word.is_empty() {
                if !tokens.contains(word.as_str()) {
                    tokens.insert(word.clone());
                }
                word.clear();
            }
            if seen_cjk.insert(ch as u64) {
                tokens.insert(ch.to_string());
            }
            if let Some(prev) = prev_cjk {
                let key = ((prev as u64) << 32) | ch as u64;
                if seen_cjk.insert(key) {
                    tokens.insert(format!("{prev}{ch}"));
                }
            }
            prev_cjk = Some(ch);
        } else {
            if !word.is_empty() {
                if !tokens.contains(word.as_str()) {
                    tokens.insert(word.clone());
                }
                word.clear();
            }
            prev_cjk = None;
        }
    }
    if !word.is_empty() && !tokens.contains(word.as_str()) {
        tokens.insert(word);
    }
    tokens
}

/// 子串计数（大小写不敏感），不整篇转小写分配内存。
fn count_matches(text: &str, query_lower: &str) -> usize {
    if !query_lower.bytes().any(|b| b.is_ascii_alphabetic()) {
        return text.matches(query_lower).count();
    }
    let (hay, needle) = (text.as_bytes(), query_lower.as_bytes());
    if needle.is_empty() || hay.len() < needle.len() {
        return 0;
    }
    let mut count = 0;
    let mut i = 0;
    while i + needle.len() <= hay.len() {
        if hay[i].eq_ignore_ascii_case(&needle[0])
            && hay[i..i + needle.len()].eq_ignore_ascii_case(needle)
        {
            count += 1;
            i += needle.len();
        } else {
            i += 1;
        }
    }
    count
}

/// 倒排索引：词 -> 文档集合，外加每篇文档的词集以便增量更新。
/// 索引是可重建数据（不进备份），落盘在 `.eirvan/indexes/`，
/// 用文档指纹校验新鲜度，指纹对不上就重建，绝不拿旧索引答题。
#[derive(Default)]
struct SearchIndex {
    postings: std::collections::HashMap<String, std::collections::HashSet<ObjectId>>,
    doc_tokens: std::collections::HashMap<ObjectId, std::collections::HashSet<String>>,
    /// 保存后待重新索引的文档：不在保存路径上做分词（保编辑流畅），
    /// 下次搜索前增量补齐。
    stale: std::collections::HashSet<ObjectId>,
    dirty: bool,
}

impl SearchIndex {
    fn upsert(&mut self, id: ObjectId, content: &str) {
        self.remove(id);
        let tokens = tokenize(content);
        for token in &tokens {
            self.postings.entry(token.clone()).or_default().insert(id);
        }
        self.doc_tokens.insert(id, tokens);
        self.dirty = true;
    }

    fn remove(&mut self, id: ObjectId) {
        self.stale.remove(&id);
        if let Some(tokens) = self.doc_tokens.remove(&id) {
            for token in tokens {
                if let Some(set) = self.postings.get_mut(&token) {
                    set.remove(&id);
                }
            }
            self.dirty = true;
        }
    }

    /// 候选文档：查询每个词的命中集合取交集。英文词允许子串匹配
    /// （搜 rust 能找到 rustacean），靠扫词表实现，词表远小于全文。
    fn candidates(&self, query_tokens: &std::collections::HashSet<String>) -> Vec<ObjectId> {
        let mut result: Option<std::collections::HashSet<ObjectId>> = None;
        for qt in query_tokens {
            let mut hits = std::collections::HashSet::new();
            if qt.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                for (token, set) in &self.postings {
                    if token.contains(qt.as_str()) {
                        hits.extend(set.iter().copied());
                    }
                }
            } else if let Some(set) = self.postings.get(qt) {
                hits.extend(set.iter().copied());
            }
            result = Some(match result {
                None => hits,
                Some(prev) => prev.intersection(&hits).copied().collect(),
            });
            if result.as_ref().is_some_and(|r| r.is_empty()) {
                break;
            }
        }
        result.unwrap_or_default().into_iter().collect()
    }
}

/// 今天的日期（北京时间，YYYY-MM-DD）。
pub fn today_beijing() -> String {
    let secs = now_secs() + 8 * 3600;
    let days = secs.div_euclid(86400);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y}-{m:02}-{d:02}")
}

/// 星期几（中文），date 为 YYYY-MM-DD。手算历法，无第三方日期库。
pub fn weekday_zh(date: &str) -> Option<&'static str> {
    let mut parts = date.split('-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: i64 = parts.next()?.parse().ok()?;
    let d: i64 = parts.next()?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    // days-from-civil（Howard Hinnant），1970-01-01 为周四
    let y_adj = if m <= 2 { y - 1 } else { y };
    let era = y_adj.div_euclid(400);
    let yoe = y_adj.rem_euclid(400);
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(match days.rem_euclid(7) {
        0 => "星期四",
        1 => "星期五",
        2 => "星期六",
        3 => "星期日",
        4 => "星期一",
        5 => "星期二",
        _ => "星期三",
    })
}

impl Workspace {
    /// 每日笔记：按日期标题打开已有日记，没有就用模板创建。
    /// 同一天多次调用返回同一篇（幂等），不会建出重复日记。
    pub fn open_or_create_daily(&mut self, date: &str) -> Result<ObjectId> {
        let weekday = weekday_zh(date)
            .ok_or_else(|| WorkspaceError::Invalid(format!("日期格式应为 YYYY-MM-DD：{date}")))?;
        if let Some(doc) = self
            .list_documents()
            .iter()
            .find(|d| d.display_name == date)
        {
            return Ok(doc.object_id);
        }
        let content =
            format!("# {date} {weekday}\n\n## 今日计划\n\n- [ ] \n\n## 记录\n\n\n#日记\n");
        self.create_document(date, &content)
    }
}

fn collect_markdown_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            if !name.starts_with('.') {
                collect_markdown_files(&path, out);
            }
        } else if matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("md") | Some("markdown")
        ) {
            out.push(path);
        }
    }
}

/// 内置模板（名称, 正文）。占位符：{{title}} {{date}} {{weekday}}。
pub fn builtin_templates() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "会议记录",
            "# {{title}}\n\n- 日期：{{date}} {{weekday}}\n- 参会人：\n\n## 议题\n\n1. \n\n## 结论\n\n- \n\n## 待办\n\n- [ ] \n\n#会议\n",
        ),
        (
            "读书笔记",
            "# {{title}}\n\n- 作者：\n- 开始日期：{{date}}\n\n## 摘录\n\n> \n\n## 想法\n\n\n## 评分\n\n⭐⭐⭐⭐⭐\n\n#读书\n",
        ),
        (
            "周报",
            "# {{title}}\n\n周期：{{date}} 起\n\n## 本周完成\n\n- \n\n## 下周计划\n\n- [ ] \n\n## 问题与风险\n\n- \n\n#周报\n",
        ),
        (
            "项目计划",
            "# {{title}}\n\n- 创建：{{date}} {{weekday}}\n- 目标：\n\n## 里程碑\n\n- [ ] \n\n## 任务拆解\n\n- [ ] \n\n## 风险\n\n- \n\n#项目\n",
        ),
    ]
}

/// 渲染模板占位符。
pub fn render_template(template: &str, title: &str) -> String {
    let date = today_beijing();
    let weekday = weekday_zh(&date).unwrap_or("");
    template
        .replace("{{title}}", title)
        .replace("{{date}}", &date)
        .replace("{{weekday}}", weekday)
}

/// HTML 转义（正文与属性共用）。
fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// 行内 Markdown -> HTML：代码、图片、链接、双链、加粗、斜体、删除线。
/// 先转义再替换标记，原文里的 HTML 不会被当成标签执行。
fn inline_html(s: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let rest: String = chars[i..].iter().collect();
        if rest.starts_with("![[") {
            if let Some(end) = rest.find("]]") {
                let inner = &rest[3..end];
                let name = inner.split('|').next().unwrap_or(inner);
                out.push_str(&format!(
                    "<img alt=\"{}\" src=\"../{}\">",
                    escape_html(name),
                    escape_html(name)
                ));
                i += rest[..end + 2].chars().count();
                continue;
            }
        }
        if rest.starts_with("[[") {
            if let Some(end) = rest.find("]]") {
                let inner = &rest[2..end];
                let label = inner.rsplit('|').next().unwrap_or(inner);
                out.push_str(&format!(
                    "<span class=\"wikilink\">{}</span>",
                    escape_html(label)
                ));
                i += rest[..end + 2].chars().count();
                continue;
            }
        }
        if rest.starts_with("![") {
            if let Some(mid) = rest.find("](") {
                if let Some(end) = rest[mid..].find(')') {
                    let alt = &rest[2..mid];
                    let src = &rest[mid + 2..mid + end];
                    let src = if src.starts_with("Assets/") {
                        format!("../{src}")
                    } else {
                        src.to_owned()
                    };
                    out.push_str(&format!(
                        "<img alt=\"{}\" src=\"{}\">",
                        escape_html(alt),
                        escape_html(&src)
                    ));
                    i += rest[..mid + end + 1].chars().count();
                    continue;
                }
            }
        }
        if rest.starts_with('[') {
            if let Some(mid) = rest.find("](") {
                if let Some(end) = rest[mid..].find(')') {
                    let label = &rest[1..mid];
                    let href = &rest[mid + 2..mid + end];
                    out.push_str(&format!(
                        "<a href=\"{}\">{}</a>",
                        escape_html(href),
                        escape_html(label)
                    ));
                    i += rest[..mid + end + 1].chars().count();
                    continue;
                }
            }
        }
        let mut handled = false;
        for (mark, tag) in [("**", "strong"), ("~~", "del"), ("`", "code"), ("*", "em")] {
            if rest.starts_with(mark) && rest.len() > mark.len() * 2 {
                if let Some(end) = rest[mark.len()..].find(mark) {
                    if end > 0 {
                        let inner = &rest[mark.len()..mark.len() + end];
                        out.push_str(&format!(
                            "<{tag}>{}</{tag}>",
                            if tag == "code" {
                                escape_html(inner)
                            } else {
                                inline_html(inner)
                            }
                        ));
                        i += rest[..mark.len() * 2 + end].chars().count();
                        handled = true;
                        break;
                    }
                }
            }
        }
        if handled {
            continue;
        }
        let before = i;
        out.push_str(&escape_html(&chars[i].to_string()));
        i = before + 1;
    }
    out
}

/// Markdown -> 独立 HTML 文档（带基础样式，可离线打开）。
/// 支持标题、段落、列表、引用、代码块、分隔线、表格与行内标记；
/// 双链渲染为标注文本，Assets 图片路径按 Exports 目录位置上调一层。
pub fn markdown_to_html(title: &str, content: &str) -> String {
    let mut body = String::new();
    let mut in_code = false;
    let mut in_ul = false;
    let mut in_ol = false;
    let mut in_table = false;
    let mut table_header_done = false;
    let mut paragraph: Vec<String> = Vec::new();
    let flush_paragraph = |body: &mut String, paragraph: &mut Vec<String>| {
        if !paragraph.is_empty() {
            body.push_str(&format!("<p>{}</p>\n", inline_html(&paragraph.join(" "))));
            paragraph.clear();
        }
    };
    let close_lists = |body: &mut String, in_ul: &mut bool, in_ol: &mut bool| {
        if *in_ul {
            body.push_str("</ul>\n");
            *in_ul = false;
        }
        if *in_ol {
            body.push_str("</ol>\n");
            *in_ol = false;
        }
    };
    let mut lines = content.lines().peekable();
    // 跳过 frontmatter
    if lines.peek().map(|l| l.trim()) == Some("---") {
        lines.next();
        for l in lines.by_ref() {
            if l.trim() == "---" {
                break;
            }
        }
    }
    for line in lines {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            flush_paragraph(&mut body, &mut paragraph);
            close_lists(&mut body, &mut in_ul, &mut in_ol);
            if in_code {
                body.push_str("</code></pre>\n");
                in_code = false;
            } else {
                body.push_str("<pre><code>");
                in_code = true;
            }
            continue;
        }
        if in_code {
            body.push_str(&escape_html(line));
            body.push('\n');
            continue;
        }
        if trimmed.is_empty() {
            flush_paragraph(&mut body, &mut paragraph);
            close_lists(&mut body, &mut in_ul, &mut in_ol);
            if in_table {
                body.push_str("</table>\n");
                in_table = false;
                table_header_done = false;
            }
            continue;
        }
        // 表格
        if trimmed.starts_with('|') && trimmed.ends_with('|') {
            flush_paragraph(&mut body, &mut paragraph);
            close_lists(&mut body, &mut in_ul, &mut in_ol);
            let cells: Vec<&str> = trimmed
                .trim_matches('|')
                .split('|')
                .map(|c| c.trim())
                .collect();
            if cells
                .iter()
                .all(|c| !c.is_empty() && c.chars().all(|ch| ch == '-' || ch == ':' || ch == ' '))
            {
                continue; // 分隔行
            }
            if !in_table {
                body.push_str("<table>\n");
                in_table = true;
                table_header_done = false;
            }
            let tag = if table_header_done { "td" } else { "th" };
            body.push_str("<tr>");
            for cell in cells {
                body.push_str(&format!("<{tag}>{}</{tag}>", inline_html(cell)));
            }
            body.push_str("</tr>\n");
            table_header_done = true;
            continue;
        }
        if in_table {
            body.push_str("</table>\n");
            in_table = false;
            table_header_done = false;
        }
        // 标题
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            flush_paragraph(&mut body, &mut paragraph);
            close_lists(&mut body, &mut in_ul, &mut in_ol);
            body.push_str(&format!(
                "<h{hashes}>{}</h{hashes}>\n",
                inline_html(trimmed[hashes..].trim().trim_end_matches('#').trim())
            ));
            continue;
        }
        if trimmed == "---" || trimmed == "***" {
            flush_paragraph(&mut body, &mut paragraph);
            close_lists(&mut body, &mut in_ul, &mut in_ol);
            body.push_str("<hr>\n");
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("> ") {
            flush_paragraph(&mut body, &mut paragraph);
            close_lists(&mut body, &mut in_ul, &mut in_ol);
            body.push_str(&format!("<blockquote>{}</blockquote>\n", inline_html(rest)));
            continue;
        }
        // 无序列表（含待办）
        let ul_item = ["- ", "* ", "+ "]
            .iter()
            .find_map(|p| trimmed.strip_prefix(p));
        if let Some(item) = ul_item {
            flush_paragraph(&mut body, &mut paragraph);
            if in_ol {
                body.push_str("</ol>\n");
                in_ol = false;
            }
            if !in_ul {
                body.push_str("<ul>\n");
                in_ul = true;
            }
            let (checkbox, text) = if let Some(t) = item.strip_prefix("[ ] ") {
                ("<input type=\"checkbox\" disabled> ", t)
            } else if let Some(t) = item
                .strip_prefix("[x] ")
                .or_else(|| item.strip_prefix("[X] "))
            {
                ("<input type=\"checkbox\" checked disabled> ", t)
            } else {
                ("", item)
            };
            body.push_str(&format!("<li>{checkbox}{}</li>\n", inline_html(text)));
            continue;
        }
        // 有序列表
        let ol_item = trimmed
            .split_once(". ")
            .filter(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
            .map(|(_, rest)| rest);
        if let Some(item) = ol_item {
            flush_paragraph(&mut body, &mut paragraph);
            if in_ul {
                body.push_str("</ul>\n");
                in_ul = false;
            }
            if !in_ol {
                body.push_str("<ol>\n");
                in_ol = true;
            }
            body.push_str(&format!("<li>{}</li>\n", inline_html(item)));
            continue;
        }
        close_lists(&mut body, &mut in_ul, &mut in_ol);
        paragraph.push(trimmed.to_owned());
    }
    flush_paragraph(&mut body, &mut paragraph);
    close_lists(&mut body, &mut in_ul, &mut in_ol);
    if in_table {
        body.push_str("</table>\n");
    }
    if in_code {
        body.push_str("</code></pre>\n");
    }
    format!(
        "<!DOCTYPE html>\n<html lang=\"zh-CN\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <title>{}</title>\n<style>\n\
         body{{font-family:system-ui,\"Microsoft YaHei\",sans-serif;max-width:760px;\
         margin:40px auto;padding:0 20px;line-height:1.7;color:#1f2328}}\n\
         pre{{background:#f6f8fa;padding:12px;border-radius:8px;overflow-x:auto}}\n\
         code{{background:#eff1f3;padding:1px 5px;border-radius:4px}}\n\
         pre code{{background:none;padding:0}}\n\
         blockquote{{border-left:4px solid #d0d7de;margin:0;padding:0 16px;color:#57606a}}\n\
         table{{border-collapse:collapse}}th,td{{border:1px solid #d0d7de;padding:6px 12px}}\n\
         img{{max-width:100%}}.wikilink{{color:#0969da}}\n\
         </style>\n</head>\n<body>\n{body}</body>\n</html>\n",
        escape_html(title)
    )
}

/// 写作统计：字数口径为去空白字符数，阅读时长按 400 字/分钟估算。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TextStats {
    pub chars: usize,
    pub non_space_chars: usize,
    pub cjk_chars: usize,
    pub lines: usize,
    pub paragraphs: usize,
    pub reading_minutes: usize,
}

pub fn text_stats(content: &str) -> TextStats {
    let mut st = TextStats {
        lines: if content.is_empty() {
            0
        } else {
            content.matches('\n').count() + 1
        },
        ..Default::default()
    };
    let mut in_paragraph = false;
    for line in content.lines() {
        if line.trim().is_empty() {
            in_paragraph = false;
        } else if !in_paragraph {
            st.paragraphs += 1;
            in_paragraph = true;
        }
    }
    for c in content.chars() {
        st.chars += 1;
        if !c.is_whitespace() {
            st.non_space_chars += 1;
        }
        if ('\u{3400}'..='\u{4dbf}').contains(&c) || ('\u{4e00}'..='\u{9fff}').contains(&c) {
            st.cjk_chars += 1;
        }
    }
    st.reading_minutes = st.non_space_chars.div_ceil(400);
    st
}

/// 替换指定行（0 起）的内容，保留原换行符；行号越界返回 None。
/// 大文档逐行编辑用：只动一行，不重排全文。
pub fn replace_line(content: &str, line_index: usize, new_text: &str) -> Option<String> {
    let mut out = String::with_capacity(content.len() + new_text.len());
    for (i, part) in content.split_inclusive('\n').enumerate() {
        if i == line_index {
            out.push_str(new_text.trim_end_matches(['\n', '\r']));
            if part.ends_with("\r\n") {
                out.push_str("\r\n");
            } else if part.ends_with('\n') {
                out.push('\n');
            }
        } else {
            out.push_str(part);
        }
    }
    // 最后一行无换行且正好是目标行时 split_inclusive 已覆盖；
    // 内容以换行结尾时多出的空行也可编辑（追加行）
    if line_index == content.matches('\n').count() && content.ends_with('\n') {
        out.push_str(new_text.trim_end_matches(['\n', '\r']));
        out.push('\n');
        return Some(out);
    }
    if line_index < content.split_inclusive('\n').count() {
        Some(out)
    } else {
        None
    }
}

/// 双链（手册 38.7）：`[[目标]]`、`[[目标|别名]]`、`[[目标#标题]]`、
/// `[[目标#标题|别名]]`、`[[目标^块ID]]`。`[[#标题]]` 表示本文内跳转。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WikiLink {
    /// 目标文档名（已去掉 `.md` 后缀）；为空表示指向本文。
    pub target: String,
    pub alias: Option<String>,
    pub heading: Option<String>,
    pub block: Option<String>,
    /// 原文中的完整写法，如 `[[项目计划|查看]]`。
    pub raw: String,
}

/// 解析正文中的双链。代码块与行内代码里的 `[[...]]` 不算链接。
/// 同一目标多次出现只保留第一次（关系层面去重）。
pub fn parse_wiki_links(content: &str) -> Vec<WikiLink> {
    let mut links: Vec<WikiLink> = Vec::new();
    let mut in_fence = false;
    for line in content.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        // 去掉行内代码段，避免把示例写法当链接
        let mut visible = String::with_capacity(line.len());
        let mut in_code = false;
        for c in line.chars() {
            if c == '`' {
                in_code = !in_code;
                continue;
            }
            if !in_code {
                visible.push(c);
            }
        }
        let mut rest = visible.as_str();
        while let Some(start) = rest.find("[[") {
            let after = &rest[start + 2..];
            let Some(end) = after.find("]]") else { break };
            let inner = &after[..end];
            rest = &after[end + 2..];
            if inner.contains('[') || inner.contains(']') || inner.trim().is_empty() {
                continue;
            }
            let (left, alias) = match inner.split_once('|') {
                Some((l, a)) => (l, Some(a.trim().to_owned())),
                None => (inner, None),
            };
            let (target_part, heading, block) = if let Some((t, b)) = left.split_once('^') {
                (t, None, Some(b.trim().to_owned()))
            } else if let Some((t, h)) = left.split_once('#') {
                (t, Some(h.trim().to_owned()), None)
            } else {
                (left, None, None)
            };
            let target = target_part
                .trim()
                .strip_suffix(".md")
                .unwrap_or(target_part.trim())
                .to_owned();
            let link = WikiLink {
                target,
                alias: alias.filter(|a| !a.is_empty()),
                heading: heading.filter(|h| !h.is_empty()),
                block: block.filter(|b| !b.is_empty()),
                raw: format!("[[{inner}]]"),
            };
            if !links.iter().any(|l| {
                l.target == link.target && l.heading == link.heading && l.block == link.block
            }) {
                links.push(link);
            }
        }
    }
    links
}

/// 一条双链的解析结果（手册 38.8）：同名多篇时不静默选错，
/// `target_id` 为空、`candidates` 列出全部候选，交给用户消歧。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedLink {
    pub link: WikiLink,
    pub target_id: Option<ObjectId>,
    pub candidates: Vec<ObjectId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backlink {
    pub source_id: ObjectId,
    pub source_name: String,
    pub link: WikiLink,
}

impl Workspace {
    fn resolve(&self, from: ObjectId, link: WikiLink) -> ResolvedLink {
        if link.target.is_empty() {
            return ResolvedLink {
                link,
                target_id: Some(from),
                candidates: vec![from],
            };
        }
        let candidates: Vec<ObjectId> = self
            .list_documents()
            .iter()
            .filter(|d| {
                d.display_name == link.target
                    || d.relative_path == link.target
                    || d.relative_path == format!("{DOCUMENTS_REL}/{}.md", link.target)
            })
            .map(|d| d.object_id)
            .collect();
        let target_id = if candidates.len() == 1 {
            Some(candidates[0])
        } else {
            None
        };
        ResolvedLink {
            link,
            target_id,
            candidates,
        }
    }

    /// 某篇文档发出的全部双链及解析结果。
    pub fn outgoing_links(&self, id: ObjectId) -> Result<Vec<ResolvedLink>> {
        let content = self.read_document(id)?;
        Ok(parse_wiki_links(&content)
            .into_iter()
            .map(|link| self.resolve(id, link))
            .collect())
    }

    /// 哪些文档链接到了这篇（手册 38.10 反向链接）。
    pub fn backlinks(&self, id: ObjectId) -> Result<Vec<Backlink>> {
        let _ = self.record(id)?;
        let mut out = Vec::new();
        for doc in self.list_documents() {
            let Ok(content) = self.read_document(doc.object_id) else {
                continue;
            };
            for link in parse_wiki_links(&content) {
                let resolved = self.resolve(doc.object_id, link.clone());
                if resolved.target_id == Some(id) {
                    out.push(Backlink {
                        source_id: doc.object_id,
                        source_name: doc.display_name.clone(),
                        link,
                    });
                }
            }
        }
        Ok(out)
    }

    /// 全空间未解析（含同名歧义）的双链清单（手册 38.11）。
    /// 只报告，不自动改用户的链接。
    pub fn unresolved_links(&self) -> Vec<(ObjectId, String, ResolvedLink)> {
        let mut out = Vec::new();
        for doc in self.list_documents() {
            if let Ok(links) = self.outgoing_links(doc.object_id) {
                for resolved in links {
                    if resolved.target_id.is_none() {
                        out.push((doc.object_id, doc.display_name.clone(), resolved));
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh() -> (tempfile::TempDir, Workspace) {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path().join("ws"), "测试空间").unwrap();
        (d, ws)
    }

    #[test]
    fn code_execution_defaults_off_and_guard_rejects() {
        let (_d, ws) = fresh();
        // 默认关闭：函数层守卫直接拒绝，不启动子进程
        assert!(!ws.code_execution_enabled());
        let err = ws.run_code_block("python", "print(1)").unwrap_err();
        assert!(err.contains("代码执行已关闭"), "实际错误：{err}");
        // 显式开启后状态持久化，关闭后恢复拒绝
        assert!(ws.set_code_execution_enabled(true).unwrap());
        assert!(ws.code_execution_enabled());
        assert!(!ws.set_code_execution_enabled(false).unwrap());
        assert!(!ws.code_execution_enabled());
        assert!(ws.run_code_block("js", "console.log(1)").is_err());
    }

    #[test]
    fn unsigned_update_manifest_never_prompts_update() {
        let (_d, ws) = fresh();
        let dir = ws.root().join("Updates");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("latest.json"),
            r#"{"version":"99.0.0","notes":"x","download_url":"https://example.invalid/x.zip","sha256":""}"#,
        )
        .unwrap();
        let info = ws.check_update();
        // 无可信公钥无法验签：fail-closed，不提示更新
        assert!(!info.has_update);
        assert!(info.error.contains("未验签"), "实际错误：{}", info.error);
    }

    #[test]
    fn create_makes_handbook_layout_and_welcome() {
        let (_d, ws) = fresh();
        for dir in [
            ".eirvan/database",
            ".eirvan/history",
            "Documents",
            "Assets/Images",
            "Native/Workbooks",
        ] {
            assert!(ws.root().join(dir).is_dir(), "缺目录 {dir}");
        }
        assert!(ws.root().join(META_REL).is_file());
        assert_eq!(ws.list_documents().len(), 1);
        assert_eq!(ws.list_documents()[0].display_name, "Welcome");
    }

    #[test]
    fn document_lifecycle_keeps_identity() {
        let (_d, mut ws) = fresh();
        let id = ws.create_document("我的 笔记", "第一版").unwrap();
        assert_eq!(ws.read_document(id).unwrap(), "第一版");
        ws.save_document(id, "第二版").unwrap();
        ws.rename_document(id, "改名后的笔记").unwrap();
        assert_eq!(ws.read_document(id).unwrap(), "第二版");
        assert!(ws.root().join("Documents/改名后的笔记.md").is_file());
        // 同名不覆盖：自动加序号
        let other = ws.create_document("改名后的笔记", "另一篇").unwrap();
        assert_ne!(id, other);
        assert!(ws.root().join("Documents/改名后的笔记 (2).md").is_file());
        // 删除进回收站，可恢复，身份不变
        ws.trash_document(id).unwrap();
        assert_eq!(ws.list_trashed().len(), 1);
        assert!(ws.read_document(id).is_err());
        ws.restore_document(id).unwrap();
        assert_eq!(ws.read_document(id).unwrap(), "第二版");
    }

    #[test]
    fn sanitize_follows_windows_rules() {
        assert_eq!(sanitize_title("a/b:c*?").unwrap(), "a-b-c--");
        assert_eq!(sanitize_title("CON").unwrap(), "CON_");
        assert_eq!(sanitize_title("  标题.  ").unwrap(), "标题");
        assert!(sanitize_title("   ").is_err());
        assert!(sanitize_title("...").is_err());
    }

    #[test]
    fn search_hits_title_and_body() {
        let (_d, mut ws) = fresh();
        ws.create_document("Rust 学习", "所有权 所有权 借用")
            .unwrap();
        ws.create_document("随笔", "今天天气不错").unwrap();
        let hits = ws.search("所有权");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].matches, 2);
        assert_eq!(ws.search("rust").len(), 1);
        assert!(ws.search("不存在的词").is_empty());
    }

    #[test]
    fn reopen_preserves_ids_and_registers_external_files() {
        let (d, mut ws) = fresh();
        let id = ws.create_document("重要文档", "内容").unwrap();
        let root = ws.root().to_owned();
        drop(ws);
        // 模拟用户在外部放进一篇文档，并删掉注册表（5.4.2 修复场景）
        std::fs::write(root.join("Documents/外部文档.md"), "外部").unwrap();
        let ws2 = Workspace::open(&root).unwrap();
        assert_eq!(ws2.read_document(id).unwrap(), "内容");
        assert_eq!(ws2.list_documents().len(), 3);
        std::fs::remove_file(root.join(REGISTRY_REL)).unwrap();
        let ws3 = Workspace::open(&root).unwrap();
        assert_eq!(ws3.list_documents().len(), 3);
        drop(d);
    }

    #[test]
    fn open_rejects_non_workspace() {
        let d = tempfile::tempdir().unwrap();
        assert!(matches!(
            Workspace::open(d.path()),
            Err(WorkspaceError::NotAWorkspace(_))
        ));
    }

    #[test]
    fn parse_wiki_link_variants() {
        let links = parse_wiki_links(
            "看 [[项目计划]] 和 [[项目计划|查看]]、[[项目计划#开发进度]]、\
             [[项目计划^block-1]]、[[#本文小节]]、[[笔记.md]]\n\
             `[[代码里的]]` 不算\n```\n[[代码块里的]]\n```\n重复 [[项目计划]] 只记一次",
        );
        assert_eq!(links.len(), 5);
        assert_eq!(links[0].target, "项目计划");
        assert_eq!(
            parse_wiki_links("[[项目计划|查看]]")[0].alias.as_deref(),
            Some("查看")
        );
        assert_eq!(links[1].heading.as_deref(), Some("开发进度"));
        assert_eq!(links[2].block.as_deref(), Some("block-1"));
        assert_eq!(links[3].target, "");
        assert_eq!(links[3].heading.as_deref(), Some("本文小节"));
        assert_eq!(links[4].target, "笔记");
    }

    #[test]
    fn links_backlinks_and_unresolved() {
        let (_d, mut ws) = fresh();
        let plan = ws.create_document("项目计划", "# 项目计划").unwrap();
        let note = ws
            .create_document("随笔", "参考 [[项目计划]]，还有 [[不存在的文档]]")
            .unwrap();
        let out = ws.outgoing_links(note).unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].target_id, Some(plan));
        assert_eq!(out[1].target_id, None);
        let back = ws.backlinks(plan).unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].source_id, note);
        let unresolved = ws.unresolved_links();
        assert_eq!(unresolved.len(), 1);
        assert_eq!(unresolved[0].2.link.target, "不存在的文档");
    }

    #[test]
    fn save_snapshots_and_restore_keeps_current() {
        let (_d, mut ws) = fresh();
        let id = ws.create_document("日记", "第一版").unwrap();
        assert_eq!(ws.history(id).unwrap().len(), 1);
        ws.save_document(id, "第二版").unwrap();
        ws.save_document(id, "第二版").unwrap(); // 内容未变，不产生新版本
        let versions = ws.history(id).unwrap();
        assert_eq!(versions.len(), 2);
        assert_eq!(ws.read_version(id, versions[0].ts).unwrap(), "第一版");
        ws.restore_version(id, versions[0].ts).unwrap();
        assert_eq!(ws.read_document(id).unwrap(), "第一版");
        // 恢复前的「第二版」仍在历史里，可再恢复回去
        let versions = ws.history(id).unwrap();
        assert!(versions.len() >= 3);
        assert_eq!(ws.read_version(id, versions[1].ts).unwrap(), "第二版");
        ws.milestone(id, "定稿").unwrap();
        assert!(ws
            .history(id)
            .unwrap()
            .iter()
            .any(|v| v.tag.as_deref() == Some("定稿")));
    }

    #[test]
    fn import_asset_classifies_dedupes_and_tracks_references() {
        let (d, mut ws) = fresh();
        let src = d.path().join("照片.png");
        std::fs::write(&src, b"fake-png-bytes").unwrap();
        let first = ws.import_asset(&src).unwrap();
        assert!(!first.deduplicated);
        assert_eq!(first.relative_path, "Assets/Images/照片.png");
        // 同内容换个名字再导入：复用已有资源，不复制
        let src2 = d.path().join("副本.png");
        std::fs::write(&src2, b"fake-png-bytes").unwrap();
        let again = ws.import_asset(&src2).unwrap();
        assert!(again.deduplicated);
        assert_eq!(again.object_id, first.object_id);
        assert_eq!(ws.list_assets().len(), 1);
        // 同名不同内容：加序号，不覆盖
        let src3 = d.path().join("sub").join("照片.png");
        std::fs::create_dir_all(src3.parent().unwrap()).unwrap();
        std::fs::write(&src3, b"different-bytes").unwrap();
        let third = ws.import_asset(&src3).unwrap();
        assert_eq!(third.relative_path, "Assets/Images/照片 (2).png");
        // 音频归档
        let mp3 = d.path().join("录音.mp3");
        std::fs::write(&mp3, b"fake-mp3").unwrap();
        assert_eq!(
            ws.import_asset(&mp3).unwrap().relative_path,
            "Assets/Audio/录音.mp3"
        );
        // 引用与孤立
        assert_eq!(ws.orphan_assets().len(), 3);
        ws.create_document("游记", "![照片](Assets/Images/照片.png)")
            .unwrap();
        assert_eq!(ws.asset_references(first.object_id).unwrap().len(), 1);
        assert_eq!(ws.orphan_assets().len(), 2);
    }

    #[test]
    fn doctor_and_export_tasks() {
        let (_t, mut ws) = fresh();
        ws.create_document("甲", "- [] 做事\n- [x] 已做\n").unwrap();
        assert!(ws.doctor_report().contains("未完成待办 1 项"));
        let (n, path) = ws.export_open_tasks().unwrap();
        assert_eq!(n, 1);
        assert!(std::fs::read_to_string(path).unwrap().contains("做事"));
    }

    #[test]
    fn duplicates_broken_empty() {
        let (_t, mut ws) = fresh();
        ws.create_document("甲", "相同正文 ![图](Assets/Images/no.png)")
            .unwrap();
        ws.create_document("乙", "相同正文 ![图](Assets/Images/no.png)")
            .unwrap();
        ws.create_document("空", "# 空\n").unwrap();
        assert_eq!(ws.duplicate_documents().len(), 1);
        assert_eq!(ws.broken_asset_refs().len(), 2);
        assert!(ws.empty_documents().contains(&"空".to_owned()));
        assert_eq!(ws.trash_empty_documents().unwrap(), 1);
    }

    #[test]
    fn merge_and_split() {
        let (_t, mut ws) = fresh();
        let a = ws
            .create_document("甲", "## 一节\n内容一\n## 二节\n内容二\n")
            .unwrap();
        let b = ws.create_document("乙", "乙正文").unwrap();
        let m = ws.merge_documents(a, b).unwrap();
        assert!(ws.read_document(m).unwrap().contains("乙正文"));
        let parts = ws.split_by_headings(a).unwrap();
        assert_eq!(parts.len(), 2);
    }

    #[test]
    fn orphans_hot_and_weekly() {
        let (_t, mut ws) = fresh();
        ws.create_document("甲", "链接 [[乙]]").unwrap();
        ws.create_document("乙", "正文").unwrap();
        ws.create_document("丙", "孤立").unwrap();
        assert!(ws.orphan_documents().contains(&"丙".to_owned()));
        assert_eq!(ws.hot_documents(5)[0], ("乙".to_owned(), 1));
        let id = ws.create_weekly_review().unwrap();
        assert!(ws.read_document(id).unwrap().contains("本周数据"));
    }

    #[test]
    fn restore_all_and_favorites_export() {
        let (_t, mut ws) = fresh();
        let a = ws.create_document("甲", "正文").unwrap();
        ws.trash_document(a).unwrap();
        assert_eq!(ws.restore_all_trashed().unwrap(), 1);
        let settings = ws.root().join(".eirvan/settings");
        std::fs::create_dir_all(&settings).unwrap();
        std::fs::write(settings.join("favorites.txt"), format!("{a}\n")).unwrap();
        let (n, _) = ws.export_favorites_html().unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn export_txt_strips_marks() {
        let (_t, mut ws) = fresh();
        let id = ws.create_document("甲", "# 标题\n\n**粗**字\n").unwrap();
        let path = ws.export_txt(id).unwrap();
        let text = std::fs::read_to_string(path).unwrap();
        assert!(text.contains("标题"));
        assert!(text.contains("粗字"));
        assert!(!text.contains('#'));
    }

    #[test]
    fn line_diff_counts() {
        let d = line_diff("甲\n乙\n", "甲\n丙\n丁\n");
        assert!(d.contains("新增 2 行，删除 1 行"));
        assert!(d.contains("+ 丙"));
        assert!(d.contains("- 乙"));
    }

    #[test]
    fn export_tag_html_only_tagged() {
        let (_d, mut ws) = fresh();
        ws.create_document("甲", "内容 #工作").unwrap();
        ws.create_document("乙", "内容 #生活").unwrap();
        let (n, index) = ws.export_tag_html("工作").unwrap();
        assert_eq!(n, 1);
        assert!(index.exists());
        assert!(index.parent().unwrap().join("甲.html").exists());
    }

    #[test]
    fn writing_streak_at_least_today() {
        let (_d, mut ws) = fresh();
        ws.create_document("今天写", "x").unwrap();
        assert!(ws.writing_streak_days() >= 1);
    }

    #[test]
    fn written_today_counts_new_docs() {
        let (_d, mut ws) = fresh();
        let before = ws.written_today_chars();
        ws.create_document("今日新篇", "一二三四五").unwrap();
        assert_eq!(ws.written_today_chars() - before, 5);
    }

    #[test]
    fn empty_trash_removes_files_and_records() {
        let (_d, mut ws) = fresh();
        let a = ws.create_document("待删", "x").unwrap();
        ws.trash_document(a).unwrap();
        assert_eq!(ws.trash_count(), 1);
        assert_eq!(ws.empty_trash().unwrap(), 1);
        assert_eq!(ws.trash_count(), 0);
        assert!(ws.list_trashed().is_empty());
    }

    #[test]
    fn delete_trashed_single() {
        let (_d, mut ws) = fresh();
        let a = ws.create_document("甲", "x").unwrap();
        let b = ws.create_document("乙", "y").unwrap();
        ws.trash_document(a).unwrap();
        ws.trash_document(b).unwrap();
        assert!(ws.delete_trashed(a).is_ok());
        assert_eq!(ws.trash_count(), 1);
        assert!(ws.delete_trashed(a).is_err());
    }

    #[test]
    fn trash_orphan_assets_keeps_referenced() {
        let (dir, mut ws) = fresh();
        let img = dir.path().join("图.png");
        std::fs::write(&img, b"png").unwrap();
        let used = ws.import_asset(&img).unwrap();
        let img2 = dir.path().join("闲置.png");
        std::fs::write(&img2, b"png2").unwrap();
        ws.import_asset(&img2).unwrap();
        let rel = used.relative_path.clone();
        ws.create_document("引用", &format!("![图]({rel})"))
            .unwrap();
        assert_eq!(ws.trash_orphan_assets().unwrap(), 1);
        assert_eq!(ws.list_assets().len(), 1);
        assert!(ws.root().join(".eirvan/trash/assets/闲置.png").exists());
    }

    #[test]
    fn export_all_html_with_index() {
        let (_d, mut ws) = fresh();
        ws.create_document("甲", "# 甲").unwrap();
        ws.create_document("乙", "正文").unwrap();
        let (n, index) = ws.export_all_html().unwrap();
        assert_eq!(n, 3); // 欢迎 + 甲 + 乙
        let text = std::fs::read_to_string(&index).unwrap();
        assert!(text.contains("甲.html") && text.contains("乙.html"));
        assert!(index.parent().unwrap().join("甲.html").exists());
    }

    #[test]
    fn tasks_collect_and_toggle() {
        let (_d, mut ws) = fresh();
        let a = ws
            .create_document(
                "计划",
                "- [ ] 写代码\n- [x] 喝水\n```\n- [ ] 代码里不算\n```",
            )
            .unwrap();
        let tasks = ws.all_tasks();
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].3, "写代码");
        assert!(!tasks[0].4 && tasks[1].4);
        assert!(ws.toggle_task(a, 0).unwrap());
        assert!(ws.read_document(a).unwrap().contains("- [x] 写代码"));
        assert!(!ws.toggle_task(a, 0).unwrap());
    }

    #[test]
    fn duplicate_document_new_id() {
        let (_d, mut ws) = fresh();
        let a = ws.create_document("原文", "内容 [[原文]]").unwrap();
        let b = ws.duplicate_document(a).unwrap();
        assert_ne!(a, b);
        assert_eq!(ws.read_document(b).unwrap(), "内容 [[原文]]");
        let names: Vec<_> = ws
            .list_documents()
            .iter()
            .map(|d| d.display_name.clone())
            .collect();
        assert!(names.contains(&"原文 副本".to_owned()));
    }

    #[test]
    fn import_markdown_dir_dedupes() {
        let (d, mut ws) = fresh();
        let src = d.path().join("notes");
        std::fs::create_dir_all(src.join("子目录")).unwrap();
        std::fs::create_dir_all(src.join(".hidden")).unwrap();
        std::fs::write(src.join("甲.md"), "# 甲\n链 [[乙]]").unwrap();
        std::fs::write(src.join("子目录/乙.markdown"), "# 乙").unwrap();
        std::fs::write(src.join(".hidden/丙.md"), "# 丙").unwrap();
        std::fs::write(src.join("图片.png"), "x").unwrap();
        assert_eq!(ws.import_markdown_dir(&src).unwrap(), (2, 0));
        // 重复导入全部跳过
        assert_eq!(ws.import_markdown_dir(&src).unwrap(), (0, 2));
        let (_, edges) = ws.link_graph();
        assert_eq!(edges.len(), 1);
    }

    #[test]
    fn link_graph_nodes_edges_degree() {
        let (_d, mut ws) = fresh();
        ws.create_document("乙", "乙的内容").unwrap();
        ws.create_document("甲", "链到 [[乙]] 和 [[乙]] 和 [[不存在]]")
            .unwrap();
        ws.create_document("孤岛", "没有链接").unwrap();
        let (nodes, edges) = ws.link_graph();
        assert_eq!(edges.len(), 1);
        let (a, b) = edges[0];
        assert_eq!(nodes[a].1, "甲");
        assert_eq!(nodes[b].1, "乙");
        assert_eq!(nodes[a].2, 1);
        assert!(nodes.iter().any(|n| n.1 == "孤岛" && n.2 == 0));
    }

    #[test]
    fn replace_all_with_preview_and_history() {
        let (_d, mut ws) = fresh();
        let a = ws.create_document("甲", "苹果和苹果").unwrap();
        ws.create_document("乙", "香蕉").unwrap();
        assert_eq!(ws.preview_replace("苹果"), (1, 2));
        assert_eq!(ws.replace_all("苹果", "梨").unwrap(), (1, 2));
        assert_eq!(ws.read_document(a).unwrap(), "梨和梨");
        assert_eq!(ws.preview_replace("苹果"), (0, 0));
        // 旧版在时光机里可恢复
        assert!(ws.history(a).unwrap().len() >= 2);
        assert_eq!(ws.replace_all("", "x").unwrap(), (0, 0));
    }

    #[test]
    fn templates_render_and_create() {
        let (d, mut ws) = fresh();
        let dir = d.path().join("ws");
        let names: Vec<_> = ws.list_templates().into_iter().map(|(n, _)| n).collect();
        assert!(names.contains(&"会议记录".to_owned()));
        let id = ws.create_from_template("会议记录", "周会").unwrap();
        let content = ws.read_document(id).unwrap();
        assert!(content.starts_with("# 周会"));
        assert!(content.contains(&today_beijing()));
        assert!(!content.contains("{{"));
        // 用户模板覆盖内置同名
        std::fs::create_dir_all(dir.join("Templates")).unwrap();
        std::fs::write(dir.join("Templates/会议记录.md"), "# 自定义 {{title}}\n").unwrap();
        let id2 = ws.create_from_template("会议记录", "例会").unwrap();
        assert_eq!(ws.read_document(id2).unwrap(), "# 自定义 例会\n");
        assert!(ws.create_from_template("不存在", "x").is_err());
    }

    #[test]
    fn markdown_to_html_basics() {
        let html = markdown_to_html(
            "标题",
            "# 一级\n\n正文 **加粗** 与 [[双链|别名]] 和 <script>alert(1)</script>\n\n- [x] 完成\n- 待办\n\n| 甲 | 乙 |\n|---|---|\n| 1 | 2 |\n\n![图](Assets/Images/a.png)",
        );
        assert!(html.contains("<h1>一级</h1>"));
        assert!(html.contains("<strong>加粗</strong>"));
        assert!(html.contains("wikilink\">别名</span>"));
        assert!(html.contains("&lt;script&gt;"));
        assert!(html.contains("checked disabled"));
        assert!(html.contains("<th>甲</th>") && html.contains("<td>2</td>"));
        assert!(html.contains("src=\"../Assets/Images/a.png\""));
    }

    #[test]
    fn text_stats_counts() {
        let st = text_stats("# 标题\n\n第一段文字。\n第二行。\n\n新段落 abc");
        assert_eq!(st.lines, 6);
        assert_eq!(st.paragraphs, 3);
        assert_eq!(st.cjk_chars, 13);
        assert!(st.non_space_chars > st.cjk_chars);
        assert_eq!(text_stats("").lines, 0);
        assert_eq!(text_stats(&"字".repeat(801)).reading_minutes, 3);
    }

    #[test]
    fn replace_line_keeps_newlines_and_bounds() {
        assert_eq!(
            replace_line("甲\n乙\n丙", 1, "乙改").unwrap(),
            "甲\n乙改\n丙"
        );
        assert_eq!(
            replace_line("甲\r\n乙\r\n", 0, "甲改").unwrap(),
            "甲改\r\n乙\r\n"
        );
        assert_eq!(replace_line("甲\n", 1, "新行").unwrap(), "甲\n新行\n");
        assert!(replace_line("甲\n乙", 5, "x").is_none());
    }

    #[test]
    fn daily_note_is_idempotent_with_template() {
        let (_d, mut ws) = fresh();
        assert_eq!(weekday_zh("2026-12-28"), Some("星期一"));
        let a = ws.open_or_create_daily("2026-12-28").unwrap();
        let b = ws.open_or_create_daily("2026-12-28").unwrap();
        assert_eq!(a, b);
        let content = ws.read_document(a).unwrap();
        assert!(content.contains("# 2026-12-28 星期一"));
        assert!(content.contains("#日记"));
        assert_eq!(ws.documents_with_tag("日记", true), vec![a]);
        assert!(ws.open_or_create_daily("2026/12/28").is_err());
    }

    #[test]
    fn search_index_incremental_and_persistent() {
        let (d, mut ws) = fresh();
        let a = ws
            .create_document("甲", "性能优化与 rustacean 笔记")
            .unwrap();
        let b = ws.create_document("乙", "完全无关的内容").unwrap();
        assert_eq!(ws.search("性能").len(), 1);
        assert_eq!(ws.search("rust")[0].object_id, a, "英文子串应命中");
        assert!(ws.search("不存在的词组xyz").is_empty());
        // 索引建好后改文档，增量更新应立刻反映
        ws.save_document(b, "现在也有性能话题了").unwrap();
        assert_eq!(ws.search("性能").len(), 2);
        ws.save_document(a, "改掉了").unwrap();
        assert_eq!(ws.search("性能").len(), 1);
        // 进回收站后搜不到，恢复后能搜到
        ws.trash_document(b).unwrap();
        assert!(ws.search("性能").is_empty());
        ws.restore_document(b).unwrap();
        assert_eq!(ws.search("性能").len(), 1);
        // 重开工作空间：落盘索引指纹校验通过可直接用
        let ws2 = Workspace::open(d.path().join("ws")).unwrap();
        assert_eq!(ws2.search("性能").len(), 1);
        assert!(d
            .path()
            .join("ws/.eirvan/indexes/search-index.json")
            .is_file());
    }

    #[test]
    fn outline_extracts_headings_and_skips_code() {
        let content = "---\ntitle: x\n---\n# 一级 **标题**\n正文 #标签 不是标题\n\
            ## 二级 ##\n```\n# 代码里的不是标题\n```\n### 三级 `code`\n####### 七个井号不是标题";
        let outline = parse_outline(content);
        assert_eq!(
            outline
                .iter()
                .map(|h| (h.level, h.text.as_str(), h.line))
                .collect::<Vec<_>>(),
            vec![(1, "一级 标题", 4), (2, "二级", 6), (3, "三级 code", 10)]
        );
    }

    #[test]
    fn backup_verify_restore_roundtrip_and_tamper_rejected() {
        let (_d, mut ws) = fresh();
        let id = ws
            .create_document("重要笔记", "正文 #工作 [[Welcome]]")
            .unwrap();
        ws.save_document(id, "正文第二版 #工作").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let backup = dir.path().join("backup1");
        let report = ws.backup_to(&backup).unwrap();
        assert!(report.files >= 3 && report.bytes > 0);
        let verify = verify_backup(&backup).unwrap();
        assert!(verify.valid, "{:?}", verify.issues);

        let restored = dir.path().join("restored");
        restore_backup(&backup, &restored).unwrap();
        let ws2 = Workspace::open(&restored).unwrap();
        assert_eq!(ws2.read_document(id).unwrap(), "正文第二版 #工作");
        assert_eq!(ws2.history(id).unwrap().len(), 2, "历史版本也应恢复");

        // 篡改备份文件 -> 校验失败、恢复拒绝
        fs::write(backup.join("Documents/重要笔记.md"), "被篡改").unwrap();
        let verify = verify_backup(&backup).unwrap();
        assert!(!verify.valid);
        assert!(restore_backup(&backup, &dir.path().join("restored2")).is_err());
        // 拒绝覆盖非空目标
        let backup2 = dir.path().join("backup2");
        ws.backup_to(&backup2).unwrap();
        assert!(restore_backup(&backup2, &restored).is_err());
    }

    #[test]
    fn tags_parse_hierarchy_and_exclusions() {
        let content = "---\ntags: [元数据标签, 工作]\n---\n# 标题不是标签\n\
            正文 #工作/项目/EIRVAN 和 #学习/Rust，网址 http://example.com#frag 不算，\
            期号 #123 不算，`#代码里` 不算\n```\n#include <stdio.h>\n```\n重复 #工作";
        let tags = parse_tags(content);
        assert_eq!(
            tags,
            vec!["元数据标签", "工作", "工作/项目/EIRVAN", "学习/Rust"]
        );
    }

    #[test]
    fn tag_query_includes_children_and_rename_updates_docs() {
        let (_d, mut ws) = fresh();
        let a = ws.create_document("甲", "#工作/项目 进度").unwrap();
        let b = ws.create_document("乙", "#学习/Rust 笔记").unwrap();
        ws.create_document("丙", "没有标签").unwrap();
        assert_eq!(ws.documents_with_tag("工作", true), vec![a]);
        assert!(ws.documents_with_tag("工作", false).is_empty());
        assert_eq!(ws.documents_with_tag("学习", true), vec![b]);
        assert_eq!(ws.all_tags().len(), 2);
        let changed = ws.rename_tag("工作", "事业").unwrap();
        assert_eq!(changed, 1);
        assert_eq!(ws.document_tags(a).unwrap(), vec!["事业/项目"]);
        assert!(ws.read_document(a).unwrap().contains("#事业/项目"));
    }

    #[test]
    fn same_name_links_are_ambiguous_not_guessed() {
        let (_d, mut ws) = fresh();
        ws.create_document("同名", "第一篇").unwrap();
        ws.create_document("同名", "第二篇").unwrap();
        let src = ws.create_document("引用者", "见 [[同名]]").unwrap();
        let out = ws.outgoing_links(src).unwrap();
        assert_eq!(out[0].target_id, None);
        assert_eq!(out[0].candidates.len(), 2);
    }
    #[test]
    fn plugins_discovery_and_validation() {
        let (_t, ws) = fresh();
        assert!(ws.list_plugins().is_empty());
        let dir = ws.root().join("Plugins/demo");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("eirvan.plugin.json"), r#"{"schema_version":1,"plugin":{"id":"com.example.demo","name":"Demo","version":"1.2.3","author":"Me"},"compatibility":{"api_versions":["1"]},"runtime":{"type":"wasm","entry":"plugin.wasm"},"permissions":["documents.read"],"contributions":{"commands":[{"id":"demo.hello"}]}}"#).unwrap();
        let bad = ws.root().join("Plugins/bad");
        std::fs::create_dir_all(&bad).unwrap();
        std::fs::write(
            bad.join("eirvan.plugin.json"),
            r#"{"schema_version":2,"plugin":{"id":"bad","version":"x"},"permissions":["*"]}"#,
        )
        .unwrap();
        let list = ws.list_plugins();
        assert_eq!(list.len(), 2);
        let demo = list.iter().find(|p| p.folder == "demo").unwrap();
        assert!(demo.valid);
        assert_eq!(demo.commands, vec!["demo.hello".to_string()]);
        let badp = list.iter().find(|p| p.folder == "bad").unwrap();
        assert!(!badp.valid);
        assert!(badp.error.contains("schema_version"));
        assert!(demo.enabled);
        ws.set_plugin_enabled("com.example.demo", false).unwrap();
        let list2 = ws.list_plugins();
        assert!(!list2.iter().find(|p| p.folder == "demo").unwrap().enabled);
        ws.set_plugin_enabled("com.example.demo", true).unwrap();
        assert!(
            ws.list_plugins()
                .iter()
                .find(|p| p.folder == "demo")
                .unwrap()
                .enabled
        );
    }
}
