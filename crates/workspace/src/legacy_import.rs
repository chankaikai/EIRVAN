//! B1 旧数据保全导入第一步：旧 Flowriter 工作空间只读扫描器。
//!
//! 只读扫描源目录，生成导入清单与预检报告：每项登记相对路径、类型、
//! 三档判定（无损 / 需转换 / 暂不支持但保全）、大小、SHA-256。
//! 不写源目录、不写目标数据；无法识别的文件也登记为保全项，
//! 绝不静默丢弃。实际导入（暂存区转换、原子落位）在后续批次。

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

fn sha256_file(path: &Path) -> std::io::Result<String> {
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

fn sha256_bytes(data: &[u8]) -> String {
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
}
