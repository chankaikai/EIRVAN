//! B1 旧数据保全导入第一步：旧 Flowriter 工作空间只读扫描器。
//!
//! 只读扫描源目录，生成导入清单与预检报告：每项登记相对路径、类型、
//! 三档判定（无损 / 需转换 / 暂不支持但保全）、大小、SHA-256。
//! 不写源目录、不写目标数据；无法识别的文件也登记为保全项，
//! 绝不静默丢弃。导入落位见文件后半 import_legacy_workspace（暂存校验→原子落位→归档登记）。

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{Result, WorkspaceError};

/// 三档判定（迁移计划数据兼容三档）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LegacyTier {
    /// 可无损迁移（原文/原文件直接保留）。
    Lossless,
    /// 需要转换（格式映射后迁移，源数据保全）。
    Convert,
    /// 暂不支持但保全（显式列出、原样归档，功能就绪后再迁）。
    PreserveUnsupported,
}

impl LegacyTier {
    pub fn label(self) -> &'static str {
        match self {
            LegacyTier::Lossless => "无损",
            LegacyTier::Convert => "需转换",
            LegacyTier::PreserveUnsupported => "暂不支持但保全",
        }
    }
}

/// 旧工作空间文件类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LegacyKind {
    /// 普通 Markdown 文档。
    Markdown,
    /// Bundle 文档正文（同名文件夹 + resource/）。
    BundleDocument,
    /// Bundle 的 resource/ 资源（pic/tag/data/audio 等）。
    BundleResource,
    /// .inkwell/ 旁档（notes/refs/locks/voice/seal/replay/media）。
    InkwellSidecar,
    /// assets/ 旧式旁置资源。
    AssetsSidecar,
    /// history/ 版本快照（<16位哈希>/<毫秒>.md|.tag 等）。
    HistorySnapshot,
    /// 设置/主题文件。
    SettingsOrTheme,
    /// 图片。
    Image,
    /// 音频。
    Audio,
    /// 视频。
    Video,
    /// 其他附件（PDF/Office/压缩包等）。
    Attachment,
    /// 加密抽屉/时间胶囊等加密存储。
    EncryptedStore,
    /// 工具链目录内容。
    Toolchain,
    /// Git 仓库内部文件。
    GitInternal,
    /// 符号链接（不跟随，登记保全）。
    Symlink,
    /// 无法识别（登记保全，绝不丢弃）。
    Unknown,
}

impl LegacyKind {
    pub fn label(self) -> &'static str {
        match self {
            LegacyKind::Markdown => "Markdown 文档",
            LegacyKind::BundleDocument => "Bundle 文档",
            LegacyKind::BundleResource => "Bundle 资源",
            LegacyKind::InkwellSidecar => ".inkwell 旁档",
            LegacyKind::AssetsSidecar => "assets 旁置资源",
            LegacyKind::HistorySnapshot => "历史版本快照",
            LegacyKind::SettingsOrTheme => "设置/主题",
            LegacyKind::Image => "图片",
            LegacyKind::Audio => "音频",
            LegacyKind::Video => "视频",
            LegacyKind::Attachment => "附件",
            LegacyKind::EncryptedStore => "加密存储",
            LegacyKind::Toolchain => "工具链",
            LegacyKind::GitInternal => "Git 内部文件",
            LegacyKind::Symlink => "符号链接",
            LegacyKind::Unknown => "未识别文件",
        }
    }
}

/// 导入清单一项。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LegacyItem {
    /// 相对源根的路径，统一 `/` 分隔。
    pub relative_path: String,
    pub kind: LegacyKind,
    pub tier: LegacyTier,
    pub size: u64,
    /// SHA-256 十六进制；符号链接为链接目标字符串的哈希。
    pub sha256: String,
    /// 判定说明（如旁档子类、保全原因）。
    pub note: String,
}

/// Markdown 引用的本地资源缺失（断链）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrokenLink {
    /// 引用它的 Markdown 相对路径。
    pub document: String,
    /// 原文中的引用目标。
    pub target: String,
}

/// 预检报告。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LegacyScanReport {
    pub root: PathBuf,
    pub items: Vec<LegacyItem>,
    pub broken_links: Vec<BrokenLink>,
    /// 扫描中的非致命问题（读不了的文件等），已登记不丢弃。
    pub warnings: Vec<String>,
    pub total_bytes: u64,
}

impl LegacyScanReport {
    pub fn count_by_tier(&self, tier: LegacyTier) -> usize {
        self.items.iter().filter(|i| i.tier == tier).count()
    }

    pub fn count_by_kind(&self) -> BTreeMap<&'static str, usize> {
        let mut map = BTreeMap::new();
        for item in &self.items {
            *map.entry(item.kind.label()).or_insert(0) += 1;
        }
        map
    }

    /// 暂不支持但保全的清单（必须显式可见）。
    pub fn unsupported(&self) -> Vec<&LegacyItem> {
        self.items
            .iter()
            .filter(|i| i.tier == LegacyTier::PreserveUnsupported)
            .collect()
    }

    /// 渲染预检报告文本（UI 预览与 CLI 共用）。
    pub fn render(&self) -> String {
        let mut out = String::new();
        out.push_str("# 旧 Flowriter 工作空间预检报告（只读扫描，未导入）\n\n");
        out.push_str(&format!("源目录：{}\n", self.root.display()));
        out.push_str(&format!(
            "共 {} 个文件，{} 字节。源目录未做任何修改。\n\n",
            self.items.len(),
            self.total_bytes
        ));
        out.push_str("## 三档判定汇总\n\n");
        for tier in [
            LegacyTier::Lossless,
            LegacyTier::Convert,
            LegacyTier::PreserveUnsupported,
        ] {
            out.push_str(&format!(
                "- {}：{} 项\n",
                tier.label(),
                self.count_by_tier(tier)
            ));
        }
        out.push_str("\n## 按类型汇总\n\n");
        for (kind, count) in self.count_by_kind() {
            out.push_str(&format!("- {kind}：{count} 项\n"));
        }
        out.push_str("\n## 断链 / 缺失资源\n\n");
        if self.broken_links.is_empty() {
            out.push_str("未发现断链。\n");
        } else {
            for link in &self.broken_links {
                out.push_str(&format!(
                    "- {} 引用的 {} 不存在\n",
                    link.document, link.target
                ));
            }
        }
        out.push_str("\n## 暂不支持但保全（显式列出，不会静默丢失）\n\n");
        let unsupported = self.unsupported();
        if unsupported.is_empty() {
            out.push_str("无。\n");
        } else {
            for item in unsupported {
                out.push_str(&format!(
                    "- {}（{}，{}）\n",
                    item.relative_path,
                    item.kind.label(),
                    item.note
                ));
            }
        }
        if !self.warnings.is_empty() {
            out.push_str("\n## 扫描警告\n\n");
            for w in &self.warnings {
                out.push_str(&format!("- {w}\n"));
            }
        }
        out.push_str("\n## 导入清单\n\n");
        for item in &self.items {
            out.push_str(&format!(
                "- [{}] {}（{}，{} 字节，sha256:{}…）{}\n",
                item.tier.label(),
                item.relative_path,
                item.kind.label(),
                item.size,
                &item.sha256[..item.sha256.len().min(12)],
                if item.note.is_empty() {
                    String::new()
                } else {
                    format!(" — {}", item.note)
                }
            ));
        }
        out
    }
}

const IMAGE_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "svg", "ico", "avif",
];
const AUDIO_EXTS: &[&str] = &[
    "mp3", "wav", "ogg", "flac", "m4a", "aac", "opus", "mid", "midi",
];
const VIDEO_EXTS: &[&str] = &["mp4", "webm", "mov", "mkv", "avi", "m4v"];
const ATTACHMENT_EXTS: &[&str] = &[
    "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "zip", "7z", "rar", "tar", "gz", "epub",
    "csv", "tsv", "json", "xml", "html", "htm", "txt", "rtf", "odt",
];

fn ext_lower(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

pub(crate) fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub(crate) fn sha256_bytes(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

/// 按相对路径段判定类型与三档。`is_bundle_doc` 由调用方结合目录结构判定。
fn classify(rel: &Path, is_bundle_doc: bool) -> (LegacyKind, LegacyTier, String) {
    let parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    let name = parts.last().cloned().unwrap_or_default();
    let name_lower = name.to_ascii_lowercase();
    let ext = ext_lower(rel);
    let has_part = |p: &str| parts.iter().any(|x| x == p);

    if has_part(".git") {
        return (
            LegacyKind::GitInternal,
            LegacyTier::Lossless,
            "Git 仓库原样保留".into(),
        );
    }
    if has_part("toolchains") {
        return (
            LegacyKind::Toolchain,
            LegacyTier::PreserveUnsupported,
            "工具链不复用旧安装，保全登记后按需重装".into(),
        );
    }
    // 历史快照：history/<16位十六进制>/<毫秒>.md|.tag、name.txt、dismissed.json
    if parts.len() >= 3 && parts[parts.len() - 3] == "history" {
        return (
            LegacyKind::HistorySnapshot,
            LegacyTier::Convert,
            "历史路径键需映射到新对象 ID".into(),
        );
    }
    if has_part(".inkwell") {
        let (tier, note) = match name_lower.as_str() {
            "notes.json" => (LegacyTier::Convert, "页边便条，转换锚定格式"),
            "refs.json" => (LegacyTier::Convert, "参考资料抽屉，转换格式"),
            "voice.json" => (LegacyTier::Convert, "语音便签索引，转换格式"),
            "locks.json" => (
                LegacyTier::PreserveUnsupported,
                "段落锁定，功能就绪后凭保全数据再迁",
            ),
            "replay.json" => (
                LegacyTier::PreserveUnsupported,
                "书写回放，功能就绪后凭保全数据再迁",
            ),
            "seal.json" => (
                LegacyTier::PreserveUnsupported,
                "执行封存，验签就绪前原样保全",
            ),
            _ if has_part("media") => (LegacyTier::Lossless, "语音便签媒体，原文件保留"),
            _ => (LegacyTier::PreserveUnsupported, "未知旁档，原样保全"),
        };
        return (LegacyKind::InkwellSidecar, tier, note.into());
    }
    if has_part("resource") {
        let (tier, note) = if has_part("tag") || has_part("data") {
            (LegacyTier::Convert, "Bundle 标注/数据，转换格式")
        } else {
            (LegacyTier::Lossless, "Bundle 资源原文件保留")
        };
        return (LegacyKind::BundleResource, tier, note.into());
    }
    if has_part("assets") {
        return (
            LegacyKind::AssetsSidecar,
            LegacyTier::Lossless,
            "旧式旁置资源原文件保留".into(),
        );
    }
    if is_bundle_doc {
        return (
            LegacyKind::BundleDocument,
            LegacyTier::Lossless,
            "Bundle 正文原文保留，与 resource 一起迁移".into(),
        );
    }
    if ext == "md" || ext == "markdown" {
        return (
            LegacyKind::Markdown,
            LegacyTier::Lossless,
            "正文原文保留".into(),
        );
    }
    // 设置/主题：已知键名文件、settings/theme 命名的 json/css
    if name_lower.contains("settings")
        || name_lower.starts_with("inkwell.")
        || name_lower.starts_with("flowriter.workspace")
        || (name_lower.contains("theme") && (ext == "json" || ext == "css"))
        || has_part("themes")
    {
        let (tier, note) = if ext == "css" {
            (
                LegacyTier::PreserveUnsupported,
                "市场 CSS 主题完整效果暂不支持，原样保全",
            )
        } else {
            (LegacyTier::Convert, "设置/主题逐键映射转换")
        };
        return (LegacyKind::SettingsOrTheme, tier, note.into());
    }
    // 加密存储：抽屉/胶囊/保险箱
    if ["capsule", "drawer", "vault", "store"]
        .iter()
        .any(|k| name_lower.contains(k))
        && (ext == "enc" || ext == "bin" || ext == "json" || ext.is_empty())
    {
        return (
            LegacyKind::EncryptedStore,
            LegacyTier::Convert,
            "加密存储，需密码解密后重加密迁移".into(),
        );
    }
    if IMAGE_EXTS.contains(&ext.as_str()) {
        return (LegacyKind::Image, LegacyTier::Lossless, String::new());
    }
    if AUDIO_EXTS.contains(&ext.as_str()) {
        return (LegacyKind::Audio, LegacyTier::Lossless, String::new());
    }
    if VIDEO_EXTS.contains(&ext.as_str()) {
        return (LegacyKind::Video, LegacyTier::Lossless, String::new());
    }
    if ATTACHMENT_EXTS.contains(&ext.as_str()) {
        return (LegacyKind::Attachment, LegacyTier::Lossless, String::new());
    }
    (
        LegacyKind::Unknown,
        LegacyTier::PreserveUnsupported,
        "无法识别，原样保全不丢弃".into(),
    )
}

/// 提取 Markdown 中的本地引用目标（图片/链接），跳过外链与锚点。
fn local_refs(content: &str) -> Vec<String> {
    let mut refs = Vec::new();
    let bytes = content.as_bytes();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == b']' && bytes[i + 1] == b'(' {
            if let Some(end) = content[i + 2..].find(')') {
                let raw = content[i + 2..i + 2 + end].trim();
                let target = raw
                    .trim_matches(|c| c == '<' || c == '>')
                    .split_whitespace()
                    .next()
                    .unwrap_or("");
                if !target.is_empty()
                    && !target.starts_with('#')
                    && !target.contains("://")
                    && !target.starts_with("mailto:")
                    && !target.starts_with("data:")
                    && !target.starts_with("inkwell://")
                {
                    refs.push(target.to_string());
                }
                i += 2 + end + 1;
                continue;
            }
        }
        i += 1;
    }
    refs
}

/// 只读扫描旧 Flowriter 工作空间目录，生成导入清单与预检报告。
pub fn scan_legacy_workspace(root: &Path) -> Result<LegacyScanReport> {
    if !root.is_dir() {
        return Err(WorkspaceError::Invalid(format!(
            "{} 不是目录，无法扫描旧工作空间",
            root.display()
        )));
    }
    let mut items = Vec::new();
    let mut warnings = Vec::new();
    let mut broken_links = Vec::new();
    let mut total_bytes = 0u64;

    // 显式栈递归，排序保证清单稳定；不跟随符号链接。
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    let mut files: Vec<PathBuf> = Vec::new();
    while let Some(dir) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) => {
                warnings.push(format!("目录读不了 {}：{e}", dir.display()));
                continue;
            }
        };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            match fs::symlink_metadata(&path) {
                Ok(meta) if meta.file_type().is_symlink() => files.push(path),
                Ok(meta) if meta.is_dir() => stack.push(path),
                Ok(_) => files.push(path),
                Err(e) => warnings.push(format!("条目读不了 {}：{e}", path.display())),
            }
        }
    }
    files.sort();

    for path in &files {
        let rel = path.strip_prefix(root).unwrap_or(path);
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        let meta = match fs::symlink_metadata(path) {
            Ok(m) => m,
            Err(e) => {
                warnings.push(format!("{rel_str} 元数据读不了：{e}"));
                continue;
            }
        };
        if meta.file_type().is_symlink() {
            let target = fs::read_link(path)
                .map(|t| t.to_string_lossy().to_string())
                .unwrap_or_default();
            items.push(LegacyItem {
                relative_path: rel_str,
                kind: LegacyKind::Symlink,
                tier: LegacyTier::PreserveUnsupported,
                size: 0,
                sha256: sha256_bytes(target.as_bytes()),
                note: format!("符号链接不跟随，目标 {target}，原样保全登记"),
            });
            continue;
        }
        // Bundle 正文判定：父目录名 == 文件主干且父目录下有 resource/
        let is_bundle_doc = {
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            let parent = path.parent();
            matches!(parent, Some(p)
                if p.file_name().and_then(|n| n.to_str()) == Some(stem)
                    && p.join("resource").is_dir())
                && matches!(ext_lower(path).as_str(), "md" | "markdown")
        };
        let (kind, tier, note) = classify(rel, is_bundle_doc);
        let size = meta.len();
        let sha256 = match sha256_file(path) {
            Ok(h) => h,
            Err(e) => {
                warnings.push(format!("{rel_str} 读取失败：{e}"));
                sha256_bytes(&[])
            }
        };
        total_bytes += size;
        // Markdown 断链检测（只读正文）
        if matches!(kind, LegacyKind::Markdown | LegacyKind::BundleDocument) {
            if let Ok(content) = fs::read_to_string(path) {
                for target in local_refs(&content) {
                    let decoded = target.replace("%20", " ");
                    let resolved = path
                        .parent()
                        .map(|p| p.join(&decoded))
                        .unwrap_or_else(|| PathBuf::from(&decoded));
                    if !resolved.exists() {
                        broken_links.push(BrokenLink {
                            document: rel_str.clone(),
                            target,
                        });
                    }
                }
            }
        }
        items.push(LegacyItem {
            relative_path: rel_str,
            kind,
            tier,
            size,
            sha256,
            note,
        });
    }

    Ok(LegacyScanReport {
        root: root.to_path_buf(),
        items,
        broken_links,
        warnings,
        total_bytes,
    })
}

// B1 第二步：暂存区导入落位。
//
// 基于扫描清单把无损项导入 EIRVAN 工作空间 `Documents/`（保留相对
// 结构，Bundle 的 resource 相对引用不断）；需转换与暂不支持保全项
// 原样归档到 `.eirvan/legacy-import-archive/` 并登记，绝不静默丢弃。
// 流程：源只读复制到暂存区 → 逐项校验 SHA-256 与清单一致 →
// 原子落位（同名不同内容先备份到 `.eirvan/legacy-import-backups/`，
// 不覆盖丢失）。已导入且哈希一致的跳过（幂等）；任一项校验失败
// 整批中止并清理暂存区，不落位半成品；已落位批次可按导入记录撤销。

/// 导入动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LegacyImportAction {
    /// 无损项已落位到 Documents/。
    Imported,
    /// 目标已存在且哈希一致，跳过（幂等）。
    SkippedIdentical,
    /// 需转换/暂不支持项已原样归档登记。
    Archived,
    /// 需转换项已转换落位到 EIRVAN 数据结构（原归档保留）。
    Converted,
    /// 转换失败（已显式报告，原归档保留，不丢数据）。
    ConversionFailed,
    /// 失败（校验不一致等），整批中止。
    Failed,
}

impl LegacyImportAction {
    pub fn label(self) -> &'static str {
        match self {
            LegacyImportAction::Imported => "已导入",
            LegacyImportAction::SkippedIdentical => "已跳过（内容一致）",
            LegacyImportAction::Archived => "已归档保全",
            LegacyImportAction::Converted => "已转换落位",
            LegacyImportAction::ConversionFailed => "转换失败（原归档保留）",
            LegacyImportAction::Failed => "失败",
        }
    }
}

/// 导入记录一项（落盘 JSON，可据此撤销）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LegacyImportEntry {
    pub relative_path: String,
    pub kind: LegacyKind,
    pub tier: LegacyTier,
    pub action: LegacyImportAction,
    /// 落位/归档目标（相对目标工作空间根，`/` 分隔）；跳过时为已存在目标。
    pub destination: Option<String>,
    /// 同名冲突时原目标的备份位置（相对目标根）。
    pub backup: Option<String>,
    pub sha256: String,
    pub note: String,
}

/// 导入报告。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LegacyImportReport {
    pub source_root: PathBuf,
    pub target_root: PathBuf,
    pub imported_at: i64,
    pub entries: Vec<LegacyImportEntry>,
    /// 报告落盘位置（Markdown 与同名 JSON），相对目标根。
    pub report_path: Option<String>,
}

impl LegacyImportReport {
    pub fn count(&self, action: LegacyImportAction) -> usize {
        self.entries.iter().filter(|e| e.action == action).count()
    }

    pub fn backed_up(&self) -> usize {
        self.entries.iter().filter(|e| e.backup.is_some()).count()
    }

    pub fn render(&self) -> String {
        let mut out = String::new();
        out.push_str("# 旧 Flowriter 工作空间导入报告\n\n");
        out.push_str(&format!(
            "源目录：{}（只读，未修改）\n",
            self.source_root.display()
        ));
        out.push_str(&format!("目标工作空间：{}\n\n", self.target_root.display()));
        out.push_str(&format!(
            "- 已导入：{} 项\n- 已跳过（内容一致，幂等）：{} 项\n- 已归档保全（需转换/暂不支持，原样登记）：{} 项\n- 已转换落位：{} 项\n- 转换失败（原归档保留）：{} 项\n- 失败：{} 项\n- 同名冲突备份：{} 项\n",
            self.count(LegacyImportAction::Imported),
            self.count(LegacyImportAction::SkippedIdentical),
            self.count(LegacyImportAction::Archived),
            self.count(LegacyImportAction::Converted),
            self.count(LegacyImportAction::ConversionFailed),
            self.count(LegacyImportAction::Failed),
            self.backed_up(),
        ));
        if let Some(p) = &self.report_path {
            out.push_str(&format!("- 报告文件：{p}\n"));
        }
        out.push_str("\n## 明细\n\n");
        for e in &self.entries {
            out.push_str(&format!(
                "- [{}] {}（{}，{}）",
                e.action.label(),
                e.relative_path,
                e.kind.label(),
                e.tier.label()
            ));
            if let Some(d) = &e.destination {
                out.push_str(&format!(" -> {d}"));
            }
            if let Some(b) = &e.backup {
                out.push_str(&format!("（原文件备份：{b}）"));
            }
            if !e.note.is_empty() {
                out.push_str(&format!(" — {}", e.note));
            }
            out.push('\n');
        }
        out
    }
}

pub(crate) fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub(crate) fn join_rel(root: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(root.to_path_buf(), |p, part| p.join(part))
}

pub(crate) fn unique_stamp_dir(parent: &Path, stamp: i64) -> PathBuf {
    let mut candidate = parent.join(stamp.to_string());
    let mut n = 2;
    while candidate.exists() {
        candidate = parent.join(format!("{stamp}-{n}"));
        n += 1;
    }
    candidate
}

/// 目标相对路径：无损项进 Documents/ 保留相对结构；
/// Git 内部文件与需转换/保全项进归档区原样登记。
fn destination_rel(item: &LegacyItem, archive_stamp: &str) -> (String, bool) {
    let archive = item.tier != LegacyTier::Lossless
        || matches!(item.kind, LegacyKind::GitInternal | LegacyKind::Symlink);
    if archive {
        let name = if item.kind == LegacyKind::Symlink {
            format!("{}.symlink.txt", item.relative_path)
        } else {
            item.relative_path.clone()
        };
        (
            format!(".eirvan/legacy-import-archive/{archive_stamp}/files/{name}"),
            true,
        )
    } else {
        (format!("Documents/{}", item.relative_path), false)
    }
}

/// 基于扫描清单执行导入落位。源目录全程只读。
pub fn import_legacy_workspace(
    scan: &LegacyScanReport,
    target_root: &Path,
) -> Result<LegacyImportReport> {
    if !target_root.join(".eirvan/workspace.json").is_file() {
        return Err(WorkspaceError::NotAWorkspace(target_root.to_path_buf()));
    }
    let source = scan.root.clone();
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let (src_c, tgt_c) = (canon(&source), canon(target_root));
    if src_c == tgt_c || tgt_c.starts_with(&src_c) || src_c.starts_with(&tgt_c) {
        return Err(WorkspaceError::Invalid(
            "源目录与目标工作空间不能相同或互相嵌套，避免导入递归".into(),
        ));
    }

    let stamp = now_secs();
    let staging_root = unique_stamp_dir(&target_root.join(".eirvan/legacy-import-staging"), stamp);
    let archive_dir = unique_stamp_dir(&target_root.join(".eirvan/legacy-import-archive"), stamp);
    let archive_stamp = archive_dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| stamp.to_string());
    let backup_dir = unique_stamp_dir(&target_root.join(".eirvan/legacy-import-backups"), stamp);

    let mut report = LegacyImportReport {
        source_root: source.clone(),
        target_root: target_root.to_path_buf(),
        imported_at: stamp,
        entries: Vec::new(),
        report_path: None,
    };

    // 第一阶段：暂存 + 逐项校验。任一失败整批中止，不落位。
    struct Planned {
        item: LegacyItem,
        dest_rel: String,
        archived: bool,
        staged: Option<PathBuf>,
        backup_rel: Option<String>,
        skip: bool,
    }
    let mut planned: Vec<Planned> = Vec::new();
    let mut failure: Option<String> = None;

    for item in &scan.items {
        let (dest_rel, archived) = destination_rel(item, &archive_stamp);
        let dest_abs = join_rel(target_root, &dest_rel);
        // 幂等：目标已存在且哈希一致则跳过（归档区按 stamp 分目录，
        // 重复导入时查已有归档登记，避免重复归档）。
        let mut skip = dest_abs.is_file()
            && sha256_file(&dest_abs)
                .map(|h| h == item.sha256)
                .unwrap_or(false);
        if !skip && archived {
            skip = already_archived(target_root, item);
        }
        if skip {
            planned.push(Planned {
                item: item.clone(),
                dest_rel,
                archived,
                staged: None,
                backup_rel: None,
                skip: true,
            });
            continue;
        }
        // 复制到暂存区（符号链接写目标路径文本，不跟随）
        let staged = join_rel(&staging_root, &dest_rel);
        let stage_result = (|| -> std::io::Result<String> {
            if let Some(parent) = staged.parent() {
                fs::create_dir_all(parent)?;
            }
            if item.kind == LegacyKind::Symlink {
                let target = fs::read_link(join_rel(&source, &item.relative_path))
                    .map(|t| t.to_string_lossy().to_string())
                    .unwrap_or_default();
                let body = format!("符号链接（原样保全登记，未跟随）\n目标：{target}\n");
                fs::write(&staged, &body)?;
                // 校验链接目标哈希与清单一致
                Ok(sha256_bytes(target.as_bytes()))
            } else {
                fs::copy(join_rel(&source, &item.relative_path), &staged)?;
                sha256_file(&staged)
            }
        })();
        match stage_result {
            Ok(hash) if hash == item.sha256 => {
                let backup_rel = if dest_abs.exists() {
                    Some(format!(
                        ".eirvan/legacy-import-backups/{}/{}",
                        backup_dir
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default(),
                        dest_rel
                    ))
                } else {
                    None
                };
                planned.push(Planned {
                    item: item.clone(),
                    dest_rel,
                    archived,
                    staged: Some(staged),
                    backup_rel,
                    skip: false,
                });
            }
            Ok(_) => {
                failure = Some(format!(
                    "{} 校验失败：源文件在扫描后已变化（哈希与清单不一致），整批中止未落位",
                    item.relative_path
                ));
                report.entries.push(LegacyImportEntry {
                    relative_path: item.relative_path.clone(),
                    kind: item.kind,
                    tier: item.tier,
                    action: LegacyImportAction::Failed,
                    destination: None,
                    backup: None,
                    sha256: item.sha256.clone(),
                    note: "哈希与扫描清单不一致".into(),
                });
                break;
            }
            Err(e) => {
                failure = Some(format!(
                    "{} 暂存失败：{e}，整批中止未落位",
                    item.relative_path
                ));
                report.entries.push(LegacyImportEntry {
                    relative_path: item.relative_path.clone(),
                    kind: item.kind,
                    tier: item.tier,
                    action: LegacyImportAction::Failed,
                    destination: None,
                    backup: None,
                    sha256: item.sha256.clone(),
                    note: e.to_string(),
                });
                break;
            }
        }
    }

    if let Some(message) = failure {
        let _ = fs::remove_dir_all(&staging_root);
        write_import_report(&mut report, target_root, stamp);
        return Err(WorkspaceError::Invalid(message));
    }

    // 第二阶段：原子落位（同文件系统 rename）；中途失败按记录回滚。
    let mut landed: Vec<usize> = Vec::new();
    let mut land_error: Option<String> = None;
    for (idx, plan) in planned.iter().enumerate() {
        if plan.skip {
            report.entries.push(LegacyImportEntry {
                relative_path: plan.item.relative_path.clone(),
                kind: plan.item.kind,
                tier: plan.item.tier,
                action: LegacyImportAction::SkippedIdentical,
                destination: Some(plan.dest_rel.clone()),
                backup: None,
                sha256: plan.item.sha256.clone(),
                note: plan.item.note.clone(),
            });
            continue;
        }
        let dest_abs = join_rel(target_root, &plan.dest_rel);
        let result = (|| -> std::io::Result<()> {
            if let Some(parent) = dest_abs.parent() {
                fs::create_dir_all(parent)?;
            }
            if let Some(backup_rel) = &plan.backup_rel {
                let backup_abs = join_rel(target_root, backup_rel);
                if let Some(parent) = backup_abs.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::copy(&dest_abs, &backup_abs)?;
            }
            let staged = plan.staged.as_ref().expect("staged");
            fs::rename(staged, &dest_abs).or_else(|_| {
                fs::copy(staged, &dest_abs)?;
                fs::remove_file(staged)
            })?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                landed.push(idx);
                report.entries.push(LegacyImportEntry {
                    relative_path: plan.item.relative_path.clone(),
                    kind: plan.item.kind,
                    tier: plan.item.tier,
                    action: if plan.archived {
                        LegacyImportAction::Archived
                    } else {
                        LegacyImportAction::Imported
                    },
                    destination: Some(plan.dest_rel.clone()),
                    backup: plan.backup_rel.clone(),
                    sha256: plan.item.sha256.clone(),
                    note: plan.item.note.clone(),
                });
            }
            Err(e) => {
                land_error = Some(format!("{} 落位失败：{e}", plan.item.relative_path));
                break;
            }
        }
    }

    let _ = fs::remove_dir_all(&staging_root);

    if let Some(message) = land_error {
        // 回滚已落位项：删新文件、恢复备份
        for &idx in landed.iter().rev() {
            let plan = &planned[idx];
            let dest_abs = join_rel(target_root, &plan.dest_rel);
            let _ = fs::remove_file(&dest_abs);
            if let Some(backup_rel) = &plan.backup_rel {
                let backup_abs = join_rel(target_root, backup_rel);
                if let Some(parent) = dest_abs.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let _ = fs::copy(&backup_abs, &dest_abs);
            }
        }
        write_import_report(&mut report, target_root, stamp);
        return Err(WorkspaceError::Invalid(format!(
            "{message}；已落位项已按记录回滚"
        )));
    }

    // 归档登记：本批归档项清单落盘可查
    let archived_entries: Vec<&LegacyImportEntry> = report
        .entries
        .iter()
        .filter(|e| e.action == LegacyImportAction::Archived)
        .collect();
    if !archived_entries.is_empty() {
        let registry = archive_dir.join("archive-registry.json");
        if let Some(parent) = registry.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_vec_pretty(&archived_entries) {
            let _ = fs::write(&registry, json);
        }
    }

    write_import_report(&mut report, target_root, stamp);
    Ok(report)
}

/// 已有归档登记中是否已有同路径同哈希项（重复导入幂等）。
fn already_archived(target_root: &Path, item: &LegacyItem) -> bool {
    let archive_root = target_root.join(".eirvan/legacy-import-archive");
    let Ok(batches) = fs::read_dir(&archive_root) else {
        return false;
    };
    for batch in batches.flatten() {
        let registry = batch.path().join("archive-registry.json");
        let Ok(raw) = fs::read(&registry) else {
            continue;
        };
        let Ok(entries) = serde_json::from_slice::<Vec<LegacyImportEntry>>(&raw) else {
            continue;
        };
        if entries
            .iter()
            .any(|e| e.relative_path == item.relative_path && e.sha256 == item.sha256)
        {
            return true;
        }
    }
    false
}

pub(crate) fn write_import_report(report: &mut LegacyImportReport, target_root: &Path, stamp: i64) {
    let dir = target_root.join(".eirvan/legacy-import-reports");
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let base = match &report.report_path {
        Some(existing) => {
            let name = existing.rsplit('/').next().unwrap_or_default();
            dir.join(name.trim_end_matches(".md"))
        }
        None => {
            let mut base = dir.join(stamp.to_string());
            let mut n = 2;
            while base.with_extension("md").exists() || base.with_extension("json").exists() {
                base = dir.join(format!("{stamp}-{n}"));
                n += 1;
            }
            base
        }
    };
    let md_path = base.with_extension("md");
    let json_path = base.with_extension("json");
    report.report_path = Some(format!(
        ".eirvan/legacy-import-reports/{}",
        md_path.file_name().unwrap_or_default().to_string_lossy()
    ));
    let _ = fs::write(&md_path, report.render());
    if let Ok(json) = serde_json::to_vec_pretty(&*report) {
        let _ = fs::write(&json_path, json);
    }
}

/// 按导入记录撤销一批导入：删除本批落位/归档文件（当前哈希与记录
/// 一致才删，用户后来改过的不动并报告），恢复同名冲突备份。
/// 返回（已撤销数, 因内容已变化保留数）。
pub fn undo_legacy_import(target_root: &Path, report_json: &Path) -> Result<(usize, usize)> {
    let raw = fs::read(report_json).map_err(|e| WorkspaceError::Invalid(e.to_string()))?;
    let report: LegacyImportReport =
        serde_json::from_slice(&raw).map_err(|e| WorkspaceError::Invalid(e.to_string()))?;
    let mut undone = 0;
    let mut kept = 0;
    for entry in report.entries.iter().rev() {
        if entry.action == LegacyImportAction::Converted {
            // 转换清单：删除本批创建文件（哈希一致才删）、恢复备份、删清单
            let Some(dest_rel) = &entry.destination else {
                continue;
            };
            let manifest_abs = join_rel(target_root, dest_rel);
            let Ok(raw) = fs::read(&manifest_abs) else {
                continue;
            };
            let Ok(manifest) = serde_json::from_slice::<serde_json::Value>(&raw) else {
                kept += 1;
                continue;
            };
            let mut all_undone = true;
            if let Some(created) = manifest["created_files"].as_array() {
                for f in created {
                    let (Some(path), Some(hash)) = (f["path"].as_str(), f["sha256"].as_str())
                    else {
                        continue;
                    };
                    let abs = join_rel(target_root, path);
                    if abs.is_file() {
                        if sha256_file(&abs).unwrap_or_default() == hash {
                            let _ = fs::remove_file(&abs);
                        } else {
                            all_undone = false;
                        }
                    }
                }
            }
            if let Some(backups) = manifest["backups"].as_array() {
                for b in backups {
                    let (Some(path), Some(backup)) = (b["path"].as_str(), b["backup"].as_str())
                    else {
                        continue;
                    };
                    let backup_abs = join_rel(target_root, backup);
                    if backup_abs.is_file() {
                        let abs = join_rel(target_root, path);
                        if let Some(parent) = abs.parent() {
                            let _ = fs::create_dir_all(parent);
                        }
                        let _ = fs::copy(&backup_abs, &abs);
                    }
                }
            }
            if all_undone {
                let _ = fs::remove_file(&manifest_abs);
                undone += 1;
            } else {
                kept += 1;
            }
            continue;
        }
        if !matches!(
            entry.action,
            LegacyImportAction::Imported | LegacyImportAction::Archived
        ) {
            continue;
        }
        let Some(dest_rel) = &entry.destination else {
            continue;
        };
        let dest_abs = join_rel(target_root, dest_rel);
        if dest_abs.is_file() {
            let current = sha256_file(&dest_abs).unwrap_or_default();
            // 符号链接归档文件是登记文本，哈希口径不同，直接删登记文件
            if current == entry.sha256 || entry.kind == LegacyKind::Symlink {
                let _ = fs::remove_file(&dest_abs);
                undone += 1;
            } else {
                kept += 1;
                continue;
            }
        }
        if let Some(backup_rel) = &entry.backup {
            let backup_abs = join_rel(target_root, backup_rel);
            if backup_abs.is_file() {
                if let Some(parent) = dest_abs.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let _ = fs::copy(&backup_abs, &dest_abs);
            }
        }
    }
    Ok((undone, kept))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap as Map;

    fn write(root: &Path, rel: &str, content: &[u8]) {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn fixture() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(
            root,
            "普通笔记.md",
            "# 标题\n![图](图片.png)\n[缺](不存在.pdf)\n".as_bytes(),
        );
        write(root, "图片.png", b"\x89PNG-fake");
        // Bundle：同名文件夹 + resource/pic|tag|audio
        write(
            root,
            "我的文档/我的文档.md",
            "正文 ![图](resource/pic/a.png)\n".as_bytes(),
        );
        write(root, "我的文档/resource/pic/a.png", b"png-a");
        write(root, "我的文档/resource/tag/tags.json", b"[]");
        write(root, "我的文档/resource/audio/voice.m4a", b"audio");
        // .inkwell 旁档
        write(root, "旧文.md", "旧正文".as_bytes());
        write(root, ".inkwell/notes.json", b"[]");
        write(root, ".inkwell/locks.json", b"{}");
        write(root, ".inkwell/replay.json", b"[]");
        write(root, ".inkwell/media/v.wav", b"wav");
        // 历史快照
        write(
            root,
            "history/0123456789abcdef/1700000000000.md",
            "旧版".as_bytes(),
        );
        write(
            root,
            "history/0123456789abcdef/name.txt",
            "文档名".as_bytes(),
        );
        // 设置/主题/媒体/附件/加密/未知
        write(root, "inkwell.settings.v1.json", b"{}");
        write(root, "themes/my-theme.css", b"body{}");
        write(root, "音乐/song.mp3", b"mp3");
        write(root, "视频/clip.mp4", b"mp4");
        write(root, "附件/report.pdf", b"%PDF");
        write(root, "capsule.enc", b"secret");
        write(root, "神秘文件.xyzq", b"???");
        dir
    }

    fn snapshot(root: &Path) -> Map<String, String> {
        let mut map = Map::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    map.insert(
                        p.strip_prefix(root).unwrap().to_string_lossy().to_string(),
                        sha256_file(&p).unwrap(),
                    );
                }
            }
        }
        map
    }

    #[test]
    fn scan_classifies_and_preserves_everything() {
        let dir = fixture();
        let before = snapshot(dir.path());
        let report = scan_legacy_workspace(dir.path()).unwrap();
        // 源目录未被修改
        assert_eq!(before, snapshot(dir.path()));
        // 每个文件都登记，无一丢弃
        assert_eq!(report.items.len(), before.len());
        let by_path: Map<&str, &LegacyItem> = report
            .items
            .iter()
            .map(|i| (i.relative_path.as_str(), i))
            .collect();
        let check = |path: &str, kind: LegacyKind, tier: LegacyTier| {
            let item = by_path.get(path).unwrap_or_else(|| panic!("缺 {path}"));
            assert_eq!(item.kind, kind, "{path}");
            assert_eq!(item.tier, tier, "{path}");
            assert_eq!(item.sha256.len(), 64, "{path}");
        };
        check("普通笔记.md", LegacyKind::Markdown, LegacyTier::Lossless);
        check(
            "我的文档/我的文档.md",
            LegacyKind::BundleDocument,
            LegacyTier::Lossless,
        );
        check(
            "我的文档/resource/pic/a.png",
            LegacyKind::BundleResource,
            LegacyTier::Lossless,
        );
        check(
            "我的文档/resource/tag/tags.json",
            LegacyKind::BundleResource,
            LegacyTier::Convert,
        );
        check(
            ".inkwell/notes.json",
            LegacyKind::InkwellSidecar,
            LegacyTier::Convert,
        );
        check(
            ".inkwell/locks.json",
            LegacyKind::InkwellSidecar,
            LegacyTier::PreserveUnsupported,
        );
        check(
            ".inkwell/replay.json",
            LegacyKind::InkwellSidecar,
            LegacyTier::PreserveUnsupported,
        );
        check(
            "history/0123456789abcdef/1700000000000.md",
            LegacyKind::HistorySnapshot,
            LegacyTier::Convert,
        );
        check(
            "inkwell.settings.v1.json",
            LegacyKind::SettingsOrTheme,
            LegacyTier::Convert,
        );
        check(
            "themes/my-theme.css",
            LegacyKind::SettingsOrTheme,
            LegacyTier::PreserveUnsupported,
        );
        check("音乐/song.mp3", LegacyKind::Audio, LegacyTier::Lossless);
        check("视频/clip.mp4", LegacyKind::Video, LegacyTier::Lossless);
        check(
            "附件/report.pdf",
            LegacyKind::Attachment,
            LegacyTier::Lossless,
        );
        check(
            "capsule.enc",
            LegacyKind::EncryptedStore,
            LegacyTier::Convert,
        );
        check(
            "神秘文件.xyzq",
            LegacyKind::Unknown,
            LegacyTier::PreserveUnsupported,
        );
        // 哈希与内容一致
        assert_eq!(by_path["图片.png"].sha256, sha256_bytes(b"\x89PNG-fake"));
        // 断链：不存在.pdf 被发现，存在的图片不误报
        assert_eq!(report.broken_links.len(), 1);
        assert_eq!(report.broken_links[0].target, "不存在.pdf");
        // 暂不支持清单显式可见
        let unsupported: Vec<&str> = report
            .unsupported()
            .iter()
            .map(|i| i.relative_path.as_str())
            .collect();
        assert!(unsupported.contains(&"神秘文件.xyzq"));
        assert!(unsupported.contains(&".inkwell/locks.json"));
        // 报告文本含汇总与暂不支持清单
        let text = report.render();
        assert!(text.contains("暂不支持但保全"));
        assert!(text.contains("神秘文件.xyzq"));
        assert!(text.contains("不存在.pdf"));
    }

    #[test]
    fn scan_rejects_non_directory() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.md");
        fs::write(&file, "x").unwrap();
        assert!(scan_legacy_workspace(&file).is_err());
        assert!(scan_legacy_workspace(&dir.path().join("没有")).is_err());
    }

    #[test]
    fn scan_empty_dir_is_empty_report() {
        let dir = tempfile::tempdir().unwrap();
        let report = scan_legacy_workspace(dir.path()).unwrap();
        assert!(report.items.is_empty());
        assert!(report.broken_links.is_empty());
    }

    fn target_workspace() -> (tempfile::TempDir, crate::Workspace) {
        let dir = tempfile::tempdir().unwrap();
        let ws = crate::Workspace::create(dir.path().join("ws"), "测试").unwrap();
        (dir, ws)
    }

    #[test]
    fn import_lands_lossless_archives_rest_and_is_idempotent() {
        let src = fixture();
        let before = snapshot(src.path());
        let (_tdir, mut ws) = target_workspace();
        let scan = scan_legacy_workspace(src.path()).unwrap();
        let report = ws.import_legacy(&scan).unwrap();
        // 源目录未修改
        assert_eq!(before, snapshot(src.path()));
        // 无损项落位 Documents/ 保留相对结构，Bundle 资源相对引用不断
        let root = ws.root().to_path_buf();
        assert!(root.join("Documents/普通笔记.md").is_file());
        assert!(root.join("Documents/我的文档/我的文档.md").is_file());
        assert!(root.join("Documents/我的文档/resource/pic/a.png").is_file());
        assert!(root.join("Documents/图片.png").is_file());
        assert!(root.join("Documents/音乐/song.mp3").is_file());
        assert!(root.join("Documents/附件/report.pdf").is_file());
        // 内容与哈希一致
        assert_eq!(
            sha256_file(&root.join("Documents/我的文档/resource/pic/a.png")).unwrap(),
            sha256_bytes(b"png-a")
        );
        // 需转换/保全项归档登记，不进 Documents
        assert!(!root.join("Documents/.inkwell/locks.json").exists());
        assert!(!root.join("Documents/神秘文件.xyzq").exists());
        let archived = report.count(LegacyImportAction::Archived);
        assert!(archived >= 5, "归档数 {archived}");
        let locks = report
            .entries
            .iter()
            .find(|e| e.relative_path == ".inkwell/locks.json")
            .unwrap();
        assert_eq!(locks.action, LegacyImportAction::Archived);
        assert!(join_rel(&root, locks.destination.as_ref().unwrap()).is_file());
        // 导入报告落盘可查
        let report_rel = report.report_path.clone().unwrap();
        assert!(join_rel(&root, &report_rel).is_file());
        assert!(join_rel(&root, &report_rel.replace(".md", ".json")).is_file());
        assert!(report.render().contains("已归档保全"));
        // 重开工作空间：导入文档可见、内容完整
        let ws2 = crate::Workspace::open(&root).unwrap();
        let names: Vec<&str> = ws2
            .list_documents()
            .iter()
            .map(|d| d.display_name.as_str())
            .collect();
        assert!(names.contains(&"普通笔记"), "{names:?}");
        assert!(names.contains(&"我的文档"), "{names:?}");
        // 重复导入幂等：全部跳过，不产生新文件
        let scan2 = scan_legacy_workspace(src.path()).unwrap();
        let mut ws3 = crate::Workspace::open(&root).unwrap();
        let report2 = ws3.import_legacy(&scan2).unwrap();
        assert_eq!(report2.count(LegacyImportAction::Imported), 0);
        assert_eq!(report2.count(LegacyImportAction::Archived), 0);
        assert_eq!(
            report2.count(LegacyImportAction::SkippedIdentical),
            scan2.items.len()
        );
        assert_eq!(before, snapshot(src.path()));
    }

    #[test]
    fn import_conflict_backs_up_existing_and_undo_restores() {
        let src = fixture();
        let (_tdir, mut ws) = target_workspace();
        let root = ws.root().to_path_buf();
        // 目标已有同名不同内容
        write(&root, "Documents/普通笔记.md", "我原来的笔记".as_bytes());
        let scan = scan_legacy_workspace(src.path()).unwrap();
        let report = ws.import_legacy(&scan).unwrap();
        assert_eq!(report.backed_up(), 1);
        let entry = report
            .entries
            .iter()
            .find(|e| e.relative_path == "普通笔记.md")
            .unwrap();
        let backup_abs = join_rel(&root, entry.backup.as_ref().unwrap());
        assert_eq!(fs::read_to_string(&backup_abs).unwrap(), "我原来的笔记");
        assert!(fs::read_to_string(root.join("Documents/普通笔记.md"))
            .unwrap()
            .contains("# 标题"));
        // 按导入记录撤销：导入文件删除、备份恢复
        let report_json = join_rel(
            &root,
            &report.report_path.clone().unwrap().replace(".md", ".json"),
        );
        let (undone, kept) = undo_legacy_import(&root, &report_json).unwrap();
        assert!(undone > 0);
        assert_eq!(kept, 0);
        assert_eq!(
            fs::read_to_string(root.join("Documents/普通笔记.md")).unwrap(),
            "我原来的笔记"
        );
        assert!(!root.join("Documents/我的文档/我的文档.md").exists());
    }

    #[test]
    fn import_hash_mismatch_aborts_without_landing() {
        let src = fixture();
        let (_tdir, mut ws) = target_workspace();
        let root = ws.root().to_path_buf();
        let scan = scan_legacy_workspace(src.path()).unwrap();
        // 扫描后源文件被改：校验失败整批中止
        write(src.path(), "普通笔记.md", "改过了".as_bytes());
        let err = ws.import_legacy(&scan).unwrap_err();
        assert!(err.to_string().contains("校验失败"), "{err}");
        // 没有半成品落位，暂存区已清理
        assert!(!root.join("Documents/普通笔记.md").exists());
        assert!(!root.join("Documents/我的文档").exists());
        let staging = root.join(".eirvan/legacy-import-staging");
        let leftovers = fs::read_dir(&staging).map(|d| d.count()).unwrap_or(0);
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn import_rejects_non_workspace_and_nested_dirs() {
        let src = fixture();
        let scan = scan_legacy_workspace(src.path()).unwrap();
        let plain = tempfile::tempdir().unwrap();
        assert!(import_legacy_workspace(&scan, plain.path()).is_err());
        let (_tdir, ws) = target_workspace();
        let nested_scan = scan_legacy_workspace(ws.root()).unwrap();
        assert!(import_legacy_workspace(&nested_scan, ws.root()).is_err());
    }
}
