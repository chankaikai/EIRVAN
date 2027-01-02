//! Application logic for one open document, independent of the UI.

use eirvan_i18n::{t, tf};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use eirvan_document::{
    DecodeError, FileSizeClass, WordCounter, decode, encode_checked, file_size_class, reconcile,
};
pub use eirvan_format::write_atomic;
use eirvan_format::{FormatError, Package};

pub use eirvan_annotations::{Annotation, Kind as AnnotationKind};
pub use eirvan_document::{Block, BlockId};
pub use eirvan_history::Version;
pub use uuid::Uuid as VersionId;

#[derive(Debug)]
pub enum SessionError {
    Io(std::io::Error),
    Decode(DecodeError),
    Format(FormatError),
    ChangedOnDisk,
    /// Plain-text file over the huge-file limit (bytes).
    TooLarge(u64),
    /// Characters the file's GBK encoding cannot represent.
    Unencodable(Vec<char>),
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(v0) => write!(
                f,
                "{}",
                t("读写失败：{0}")
                    .to_owned()
                    .replace("{0}", &v0.to_string())
            ),
            Self::Decode(v0) => write!(f, "{}", v0),
            Self::Format(v0) => write!(f, "{}", v0),
            Self::TooLarge(bytes) => write!(
                f,
                "{}",
                t("文件太大（{size} MiB），超过 128 MiB 的纯文本文件不打开，以免卡死")
                    .to_owned()
                    .replace("{size}", &(bytes / (1024 * 1024)).to_string())
            ),
            Self::Unencodable(chars) => write!(
                f,
                "{}",
                t("这个文件是 GBK 编码，里面有 GBK 存不下的字符：{chars}。删掉它们，或另存为 UTF-8 再保存")
                    .to_owned()
                    .replace(
                        "{chars}",
                        &chars.iter().collect::<String>(),
                    )
            ),
            Self::ChangedOnDisk => write!(
                f,
                "{}",
                t("文件已被其他程序修改。请用“另存为”保存，避免覆盖对方的改动").to_owned()
            ),
        }
    }
}

impl std::error::Error for SessionError {}

impl From<std::io::Error> for SessionError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<DecodeError> for SessionError {
    fn from(value: DecodeError) -> Self {
        Self::Decode(value)
    }
}

impl From<FormatError> for SessionError {
    fn from(value: FormatError) -> Self {
        Self::Format(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Saved {
    /// Everything is on disk.
    Complete,
    /// The Markdown text is on disk, but versions, annotations or assets
    /// can only be kept in a `.van` file.
    TextOnly,
}

#[derive(Default)]
pub struct Session {
    path: Option<PathBuf>,
    package: Package,
    /// BLAKE3 fingerprint of the file as last read or written, to
    /// detect outside changes without retaining the whole file
    /// (a `.van` with large assets stays out of memory).
    disk: Option<String>,
    text_dirty: bool,
    extras_dirty: bool,
    /// Bumped whenever text or assets change; UI caches key on it.
    revision: u64,
}

pub fn is_van(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("van"))
}

impl Session {
    pub fn open(path: &Path) -> Result<Self, SessionError> {
        if is_van(path) {
            // Lazy: assets stay deferred in the container on disk.
            let package = Package::from_file(path)?;
            return Ok(Self {
                path: Some(path.to_owned()),
                package,
                disk: Some(fingerprint_stat(path)?),
                text_dirty: false,
                extras_dirty: false,
                revision: 0,
            });
        }
        if let Ok(meta) = std::fs::metadata(path)
            && file_size_class(meta.len()) == FileSizeClass::Huge
        {
            return Err(SessionError::TooLarge(meta.len()));
        }
        let bytes = std::fs::read(path)?;
        Self::open_from_bytes(path, bytes)
    }

    /// Opens a document whose bytes were obtained elsewhere (e.g.
    /// decrypted in memory from an encrypted folder). `path` is the
    /// display/virtual path; nothing is read from or written to it by
    /// this call, and saving is the caller's job via `render_bytes` +
    /// `mark_saved`.
    pub fn open_from_bytes(path: &Path, bytes: Vec<u8>) -> Result<Self, SessionError> {
        // A plain file opened from bytes still gets a stat
        // fingerprint when it exists on disk; encrypted-folder
        // documents (virtual path) keep the content hash.
        let fingerprint = if is_van(path) || path.exists() {
            fingerprint_stat(path).unwrap_or_else(|_| fingerprint_bytes(&bytes))
        } else {
            fingerprint_bytes(&bytes)
        };
        if !is_van(path) && file_size_class(bytes.len() as u64) == FileSizeClass::Huge {
            return Err(SessionError::TooLarge(bytes.len() as u64));
        }
        let package = if is_van(path) {
            Package::from_owned_bytes(bytes)?
        } else {
            let (text, text_format) = decode(&bytes)?;
            Package {
                blocks: reconcile(&[], &text),
                text_format,
                ..Package::default()
            }
        };
        Ok(Self {
            path: Some(path.to_owned()),
            package,
            disk: Some(fingerprint),
            text_dirty: false,
            extras_dirty: false,
            revision: 0,
        })
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Follows a rename/move of the open file so saving keeps writing to
    /// the file's new home instead of recreating the old path.
    pub fn set_path(&mut self, path: PathBuf) {
        self.path = Some(path);
    }

    /// Whether the document carries anything plain Markdown cannot:
    /// assets, annotations, or recorded versions.
    pub fn is_rich(&self) -> bool {
        !self.package.assets.is_empty()
            || !self.package.annotations.is_empty()
            || !self.package.history.versions.is_empty()
    }

    /// Top-level Markdown blocks, in order. Concatenating their text
    /// reproduces the document; the editable preview edits one at a time.
    pub fn blocks(&self) -> &[Block] {
        &self.package.blocks
    }

    pub fn text(&self) -> String {
        self.package.text()
    }

    /// Allocation-free equality against the document text. The
    /// keystroke path compares the editor value against the
    /// session on every change; joining all blocks into a String
    /// for that (6 MiB at 100k lines) was pure churn.
    pub fn text_eq(&self, other: &str) -> bool {
        self.package.text_eq(other)
    }

    /// `(chars_no_space, words)` over the blocks, no joined
    /// String. Same numbers as `word_count(&self.text())`.
    pub fn word_count(&self) -> (usize, usize) {
        let mut counter = WordCounter::default();
        for block in &self.package.blocks {
            counter.push_str(&block.text);
        }
        counter.finish()
    }

    /// [`Self::word_count`] over a byte range of the document
    /// text (a source-editor selection), feeding only the
    /// overlapping block slices. The range is clamped to char
    /// boundaries inside the blocks it touches.
    pub fn word_count_range(&self, range: std::ops::Range<usize>) -> (usize, usize) {
        let mut counter = WordCounter::default();
        let mut offset = 0usize;
        for block in &self.package.blocks {
            let end = offset + block.text.len();
            if end > range.start && offset < range.end {
                let from = range.start.saturating_sub(offset).min(block.text.len());
                let to = range.end.saturating_sub(offset).min(block.text.len());
                let from = (0..=from)
                    .rev()
                    .find(|at| block.text.is_char_boundary(*at))
                    .unwrap_or(0);
                let to = (to..=block.text.len())
                    .find(|at| block.text.is_char_boundary(*at))
                    .unwrap_or(block.text.len());
                if from < to {
                    counter.push_str(&block.text[from..to]);
                }
            }
            offset = end;
            if offset >= range.end {
                break;
            }
        }
        counter.finish()
    }

    /// Byte range block `index` occupies in the document text
    /// (`index == blocks.len()` is the empty append slot at the
    /// end). Lets the preview write-back sync the source editor
    /// with a ranged replace instead of `set_value` of the whole
    /// document per keystroke.
    pub fn block_byte_range(&self, index: usize) -> std::ops::Range<usize> {
        let start: usize = self.package.blocks[..index.min(self.package.blocks.len())]
            .iter()
            .map(|b| b.text.len())
            .sum();
        let len = self
            .package
            .blocks
            .get(index)
            .map_or(0, |block| block.text.len());
        start..start + len
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn is_dirty(&self) -> bool {
        self.text_dirty || self.extras_dirty
    }

    /// Annotations (highlights, comments, bookmarks) on this document.
    pub fn annotations(&self) -> &[Annotation] {
        &self.package.annotations
    }

    /// Adds an annotation anchored to a block (quote empty = whole
    /// block). Returns its id. Annotations only persist in `.van`.
    pub fn add_annotation(
        &mut self,
        block: BlockId,
        quote: impl Into<String>,
        kind: AnnotationKind,
    ) -> uuid::Uuid {
        let annotation = Annotation::new(block, quote, kind, now_ms());
        let id = annotation.id;
        self.package.annotations.push(annotation);
        self.extras_dirty = true;
        self.revision += 1;
        id
    }

    /// Replaces an annotation's kind payload (comment body / bookmark
    /// label / highlight colour). False when the id is unknown.
    pub fn update_annotation(&mut self, id: uuid::Uuid, kind: AnnotationKind) -> bool {
        let Some(annotation) = self.package.annotations.iter_mut().find(|a| a.id == id) else {
            return false;
        };
        annotation.kind = kind;
        self.extras_dirty = true;
        self.revision += 1;
        true
    }

    pub fn delete_annotation(&mut self, id: uuid::Uuid) -> bool {
        let before = self.package.annotations.len();
        self.package.annotations.retain(|a| a.id != id);
        let removed = self.package.annotations.len() != before;
        self.extras_dirty |= removed;
        if removed {
            self.revision += 1;
        }
        removed
    }

    /// Embedded asset bytes by file name under `assets/` (the name a
    /// Markdown reference `assets/<name>` points at).
    /// Asset bytes, unpacking a deferred `.van` entry on demand.
    pub fn asset(&self, name: &str) -> Option<std::borrow::Cow<'_, [u8]>> {
        self.package.assets.get(name).and_then(|a| a.bytes().ok())
    }

    /// Asset size without unpacking it.
    pub fn asset_len(&self, name: &str) -> Option<u64> {
        self.package.assets.get(name).map(|a| a.len())
    }

    /// Distinct past states of one paragraph, oldest first:
    /// (version id, created_at_ms, text).
    /// Unpacks deferred history objects (call before reading
    /// revisions in a render path that only has `&self`).
    pub fn materialize_history(&mut self) {
        let _ = self.package.materialize_history();
    }

    pub fn block_revisions(&self, block: BlockId) -> Vec<(VersionId, u64, String)> {
        self.package
            .history
            .block_revisions(block)
            .into_iter()
            .map(|r| (r.version, r.created_at_ms, r.text.to_owned()))
            .collect()
    }

    /// Restores a single paragraph to its state in `version`, leaving
    /// every other block untouched. The current text is committed
    /// first, so the restore can itself be undone from the time
    /// machine. False when the version has no such block.
    pub fn restore_block(&mut self, version: VersionId, block: BlockId) -> bool {
        let _ = self.package.materialize_history();
        let Some(blocks) = self.package.history.blocks_of(version) else {
            return false;
        };
        let Some(old) = blocks.iter().find(|b| b.id == block) else {
            return false;
        };
        if !self.package.blocks.iter().any(|b| b.id == block) {
            return false;
        }
        let text = old.text.clone();
        self.commit_version(t("段落回溯前自动保存"));
        for current in &mut self.package.blocks {
            if current.id == block {
                current.text = text.clone();
            }
        }
        self.text_dirty = true;
        // Preview snapshots key on revision: without the bump
        // the preview kept showing the pre-restore paragraph
        // (only the source editor refreshed).
        self.revision += 1;
        true
    }

    /// Versions, oldest first.
    pub fn versions(&self) -> &[Version] {
        &self.package.history.versions
    }

    pub fn set_text(&mut self, text: &str) {
        if self.package.text_eq(text) {
            return;
        }
        self.package.blocks = reconcile(&self.package.blocks, text);
        self.text_dirty = true;
        self.revision += 1;
    }

    /// Replaces block `index` with `edited` (or inserts it before
    /// that block when `insert`, the preview append slot), the
    /// preview focus-paragraph write-back. Only the edited block
    /// plus one neighbour each side is re-segmented — deleting
    /// the blank line between paragraphs merges them, and the
    /// merge must be seen by the splitter — so a keystroke in a
    /// 100k-line document touches three blocks instead of
    /// joining the whole text twice and reconciling against it.
    /// Returns whether the document changed.
    pub fn replace_block(&mut self, index: usize, insert: bool, edited: &str) -> bool {
        let blocks = &self.package.blocks;
        let replaced = usize::from(!insert && index < blocks.len());
        if replaced == 1 && &*blocks[index].text == edited {
            return false;
        }
        if insert && edited.is_empty() {
            return false;
        }
        // Region: one neighbour each side of the replaced span,
        // mirroring reconcile's changed-middle window.
        let lo = index.min(blocks.len()).saturating_sub(1);
        let hi = (index + replaced + 1).min(blocks.len());
        let mut region = String::new();
        for (i, block) in blocks.iter().enumerate().take(hi).skip(lo) {
            if i == index {
                region.push_str(edited);
                if !insert {
                    continue;
                }
            }
            region.push_str(&block.text);
        }
        if index >= blocks.len() {
            region.push_str(edited);
        }
        let middle = reconcile(&blocks[lo..hi], &region);
        // No-op when the region re-segments to itself (e.g. the
        // editor re-sent the same paragraph): keep ids/revision.
        if middle.len() == hi - lo
            && middle
                .iter()
                .zip(&blocks[lo..hi])
                .all(|(new, old)| new.id == old.id && new.text == old.text)
        {
            return false;
        }
        self.package.blocks.splice(lo..hi, middle);
        self.text_dirty = true;
        self.revision += 1;
        true
    }

    /// Baseline snapshot when a document is opened, so the
    /// state the user started from is always in the time
    /// machine (the first auto-snapshot otherwise captures
    /// text already edited). Quiet: opening a document must
    /// not mark it dirty.
    pub fn commit_baseline(&mut self) {
        if self.text().trim().is_empty() {
            return;
        }
        let _ = self
            .package
            .history
            .commit(&self.package.blocks, t("打开时"), now_ms());
    }

    pub fn commit_version(&mut self, label: &str) -> bool {
        let added = self
            .package
            .history
            .commit(&self.package.blocks, label, now_ms())
            .is_some();
        self.extras_dirty |= added;
        added
    }

    /// Replaces the text with a past version. The current text is committed
    /// first, so a restore can itself be undone.
    pub fn restore(&mut self, version: VersionId) -> bool {
        let _ = self.package.materialize_history();
        let Some(blocks) = self.package.history.blocks_of(version) else {
            return false;
        };
        self.commit_version(t("回溯前自动保存"));
        self.package.blocks = blocks;
        self.text_dirty = true;
        self.revision += 1;
        true
    }

    /// Stores a file as an asset and returns the Markdown that refers to it.
    pub fn add_asset(&mut self, source: &Path) -> Result<String, SessionError> {
        let bytes = std::fs::read(source)?;
        let extension = source.extension().and_then(|e| e.to_str()).unwrap_or("");
        let link = self.package.add_asset(bytes, extension);
        self.extras_dirty = true;
        self.revision += 1;
        let name: String = source
            .file_stem()
            .map(|s| s.to_string_lossy().replace(['[', ']'], ""))
            .unwrap_or_default();
        let image = ["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp"]
            .iter()
            .any(|e| extension.eq_ignore_ascii_case(e));
        let bang = if image { "!" } else { "" };
        Ok(format!("{bang}[{name}]({link})"))
    }

    /// Saves to the current path, refusing to overwrite outside changes.
    pub fn save(&mut self) -> Result<Saved, SessionError> {
        let path = self.path.clone().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, t("尚未选择保存位置"))
        })?;
        if let Some(expected) = &self.disk {
            match fingerprint_stat(&path) {
                Ok(current) if expected.starts_with("stat:") && current != *expected => {
                    return Err(SessionError::ChangedOnDisk);
                }
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        self.write(&path)
    }

    /// Saves to a path the user has just chosen.
    pub fn save_as(&mut self, path: &Path) -> Result<Saved, SessionError> {
        let saved = self.write(path)?;
        self.path = Some(path.to_owned());
        Ok(saved)
    }

    /// Renders the document to the bytes that belong at `path`
    /// (`.van` package or encoded Markdown) without touching disk.
    /// Assets are not written beside a `.md` here — inside an encrypted
    /// folder that would leak plaintext — so a rich `.md` reports
    /// `TextOnly`, same as a plain save that cannot keep extras.
    pub fn render_bytes(&mut self, path: &Path) -> Result<(Vec<u8>, Saved), SessionError> {
        if is_van(path) {
            self.commit_version(t("保存"));
            Ok((self.package.to_bytes()?, Saved::Complete))
        } else {
            let text = self.package.text();
            let bytes = encode_checked(&text, self.package.text_format)
                .map_err(SessionError::Unencodable)?;
            let saved = if self.versions().is_empty()
                && self.package.annotations.is_empty()
                && self.package.assets.is_empty()
            {
                Saved::Complete
            } else {
                Saved::TextOnly
            };
            Ok((bytes, saved))
        }
    }

    /// Fingerprint of the bytes as last read/written, for
    /// outside-change detection by a caller that stores the document
    /// elsewhere (encrypted folder). Compare with
    /// [`fingerprint_bytes`] of the current stored bytes.
    pub fn disk_fingerprint(&self) -> Option<&str> {
        self.disk.as_deref()
    }

    /// Marks the document saved with exactly these bytes (the caller
    /// stored them, e.g. encrypted). Mirrors `write`'s bookkeeping.
    pub fn mark_saved(&mut self, bytes: Vec<u8>, saved: Saved) {
        self.disk = Some(fingerprint_bytes(&bytes));
        self.text_dirty = false;
        if saved == Saved::Complete {
            self.extras_dirty = false;
        }
    }

    fn write(&mut self, path: &Path) -> Result<Saved, SessionError> {
        let saved = if is_van(path) {
            self.commit_version(t("保存"));
            // Stream to the temp file; unchanged deferred assets
            // raw-copy, nothing big is materialised in memory.
            self.package.write_atomic(path)?;
            self.disk = Some(fingerprint_stat(path)?);
            self.extras_dirty = false;
            Saved::Complete
        } else {
            let text = self.package.text();
            let bytes = encode_checked(&text, self.package.text_format)
                .map_err(SessionError::Unencodable)?;
            self.write_assets_beside(path, &text)?;
            write_atomic(path, &bytes)?;
            self.disk = Some(fingerprint_stat(path)?);
            if self.versions().is_empty() && self.package.annotations.is_empty() {
                self.extras_dirty = false;
                Saved::Complete
            } else {
                Saved::TextOnly
            }
        };
        self.text_dirty = false;
        Ok(saved)
    }

    /// Writes referenced assets to `assets/` next to a `.md` file so its
    /// links keep working. Names are content hashes, so nothing is replaced.
    fn write_assets_beside(&self, path: &Path, text: &str) -> Result<(), SessionError> {
        let used: Vec<_> = self
            .package
            .assets
            .iter()
            .filter(|(name, _)| text.contains(name.as_str()))
            .collect();
        if used.is_empty() {
            return Ok(());
        }
        let dir = path.parent().unwrap_or(Path::new(".")).join("assets");
        std::fs::create_dir_all(&dir)?;
        for (name, asset) in used {
            let target = dir.join(name);
            if !target.exists() {
                write_atomic(&target, &asset.bytes()?)?;
            }
        }
        Ok(())
    }
}

impl Session {
    /// Merges several documents into one, in the given order, separated
    /// by a horizontal rule. Assets and annotations are carried over
    /// (block ids survive, so annotations stay anchored). Version
    /// history is preserved as restorable merged versions: each source
    /// version becomes a merged version where that source's segment is
    /// at the recorded state and the other segments are current, capped
    /// so a huge history cannot bloat the result. Returns the merged
    /// session and whether it is "rich" (needs `.van`): any source was
    /// `.van` or carried assets/annotations/versions.
    pub fn merge_files(paths: &[PathBuf]) -> Result<(Self, bool), SessionError> {
        use eirvan_document::{Block, BlockId};
        use eirvan_history::{BlockRef, Version, content_hash};

        let mut segments: Vec<Vec<Block>> = Vec::new();
        let mut package = Package::default();
        let mut rich = false;
        let mut source_versions: Vec<(usize, String, Version)> = Vec::new();
        for (index, path) in paths.iter().enumerate() {
            let mut source = Self::open(path)?;
            let _ = source.package.materialize_history();
            rich |= is_van(path) || source.is_rich();
            if index > 0 {
                segments.push(vec![Block {
                    id: BlockId::new(),
                    text: std::sync::Arc::from("\n---\n\n"),
                }]);
            }
            segments.push(source.package.blocks.clone());
            package.assets.extend(source.package.assets.clone());
            package
                .annotations
                .extend(source.package.annotations.iter().cloned());
            package
                .history
                .objects
                .extend(source.package.history.objects.clone());
            let stem = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            for version in &source.package.history.versions {
                // Segment index in `segments` for this source.
                source_versions.push((segments.len() - 1, stem.clone(), version.clone()));
            }
        }
        package.blocks = segments.iter().flatten().cloned().collect();
        // Synthesize restorable merged versions from source versions.
        const MAX_VERSIONS: usize = 200;
        let skip = source_versions.len().saturating_sub(MAX_VERSIONS);
        for (segment_index, stem, version) in source_versions.into_iter().skip(skip) {
            let mut blocks: Vec<Block> = Vec::new();
            for (index, segment) in segments.iter().enumerate() {
                if index == segment_index {
                    for reference in &version.blocks {
                        if let Some(text) = package.history.objects.get(&reference.hash) {
                            blocks.push(Block {
                                id: reference.id,
                                text: text.clone(),
                            });
                        }
                    }
                } else {
                    blocks.extend(segment.iter().cloned());
                }
            }
            for block in &blocks {
                package
                    .history
                    .objects
                    .entry(content_hash(&block.text))
                    .or_insert_with(|| block.text.clone());
            }
            package.history.versions.push(Version {
                id: uuid::Uuid::new_v4(),
                created_at_ms: version.created_at_ms,
                label: tf(
                    "合并自「{stem}」· {}",
                    &[
                        ("", (version.label).to_string()),
                        ("stem", (stem).to_string()),
                    ],
                ),
                blocks: blocks
                    .iter()
                    .map(|block| BlockRef {
                        id: block.id,
                        hash: content_hash(&block.text),
                    })
                    .collect(),
            });
        }
        package
            .history
            .versions
            .sort_by_key(|version| version.created_at_ms);
        let mut session = Self {
            path: None,
            package,
            disk: None,
            text_dirty: true,
            extras_dirty: rich,
            revision: 0,
        };
        session.commit_version(t("合并文档"));
        Ok((session, rich))
    }
}

/// Image references in Markdown source: `![alt](target)` targets in
/// order, duplicates removed. Reference-style and HTML images are not
/// parsed (the preview renderer resolves those itself); this is for
/// knowing which embedded assets a document actually shows.
pub fn image_refs(text: &str) -> Vec<String> {
    let mut refs: Vec<String> = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == b'!'
            && bytes[i + 1] == b'['
            && let Some(close) = text[i + 2..].find("](")
        {
            let start = i + 2 + close + 2;
            if let Some(end) = text[start..].find(')') {
                let raw = text[start..start + end].trim();
                // Drop an optional "title" part and <angle> wrapping.
                let target = raw
                    .trim_start_matches('<')
                    .split(['>', ' ', '\t'])
                    .next()
                    .unwrap_or_default()
                    .trim_end_matches('>');
                if !target.is_empty() && !refs.iter().any(|r| r == target) {
                    refs.push(target.to_owned());
                }
                i = start + end + 1;
                continue;
            }
        }
        i += 1;
    }
    refs
}

/// True for targets the preview can show as a picture file (by
/// extension); anything else keeps the renderer's default handling.
pub fn is_image_target(target: &str) -> bool {
    let path = target.split(['?', '#']).next().unwrap_or(target);
    path.rsplit('.').next().is_some_and(|ext| {
        [
            "png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "tif", "tiff", "ico",
        ]
        .iter()
        .any(|known| ext.eq_ignore_ascii_case(known))
    })
}

/// BLAKE3 hex fingerprint of in-memory bytes (outside-change check).
pub fn fingerprint_bytes(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// Size+mtime fingerprint of a file on disk. Hashing a whole `.van`
/// (tens of MiB of assets) on every open/save cost more than the
/// lazy unpack saved; NTFS mtime resolution (100 ns) plus size is
/// the outside-change signal, same as most editors use.
fn fingerprint_stat(path: &Path) -> std::io::Result<String> {
    let meta = std::fs::metadata(path)?;
    let mtime = meta
        .modified()?
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Ok(format!("stat:{}:{mtime}", meta.len()))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_is_not_converted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.md");
        let original = b"\xEF\xBB\xBF# a\r\n\r\nb\r\n";
        std::fs::write(&path, original).unwrap();
        let mut session = Session::open(&path).unwrap();
        assert_eq!(session.save().unwrap(), Saved::Complete);
        assert_eq!(std::fs::read(&path).unwrap(), original);
    }

    #[test]
    fn van_restore_and_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.van");
        let mut session = Session::default();
        session.set_text("第一版\n");
        session.save_as(&path).unwrap();
        session.set_text("第二版\n");
        session.save().unwrap();

        let mut reopened = Session::open(&path).unwrap();
        let first = reopened.versions()[0].id;
        assert!(reopened.restore(first));
        assert_eq!(reopened.text(), "第一版\n");

        std::fs::write(&path, b"other").unwrap();
        assert!(matches!(reopened.save(), Err(SessionError::ChangedOnDisk)));
    }
    #[test]
    fn merge_keeps_text_assets_and_versions() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.md");
        std::fs::write(&a, "# 甲\n\n正文甲\n").unwrap();
        let b = dir.path().join("b.van");
        let mut source = Session::default();
        source.set_text("# 乙\n");
        source.commit_version("乙的第一版");
        let asset = dir.path().join("pic.png");
        std::fs::write(&asset, [1u8, 2, 3]).unwrap();
        let link = source.add_asset(&asset).unwrap();
        source.set_text(&format!("# 乙\n\n{link}\n"));
        source.save_as(&b).unwrap();

        let (merged, rich) = Session::merge_files(&[a, b]).unwrap();
        assert!(rich);
        let text = merged.text();
        assert!(text.contains("正文甲") && text.contains("# 乙") && text.contains("---"));
        assert!(!merged.package.assets.is_empty());
        assert!(
            merged
                .versions()
                .iter()
                .any(|version| version.label.contains("合并自「b」"))
        );
        // A synthesized version restores the whole merged document.
        let version = merged.versions()[0].id;
        let mut merged = merged;
        assert!(merged.restore(version));
        assert!(merged.text().contains("正文甲"));
    }

    #[test]
    fn annotations_round_trip_through_van() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.van");
        let mut session = Session::default();
        session.set_text("# 标题\n\n需要批注的句子在这里\n");
        let block = session.blocks()[1].id;
        let id = session.add_annotation(
            block,
            "批注",
            AnnotationKind::Comment {
                body: "改一下".into(),
            },
        );
        session.add_annotation(
            block,
            "",
            AnnotationKind::Bookmark {
                label: "重点".into(),
            },
        );
        assert!(session.is_rich() && session.is_dirty());
        session.save_as(&path).unwrap();
        let mut reopened = Session::open(&path).unwrap();
        assert_eq!(reopened.annotations().len(), 2);
        assert!(
            reopened.annotations()[0]
                .locate(reopened.blocks())
                .is_some()
        );
        assert!(reopened.update_annotation(
            id,
            AnnotationKind::Comment {
                body: "已改".into()
            }
        ));
        assert!(reopened.delete_annotation(id));
        assert_eq!(reopened.annotations().len(), 1);
        assert!(!reopened.delete_annotation(id));
    }

    #[test]
    fn restore_single_block_only() {
        let mut session = Session::default();
        session.set_text("第一段\n\n第二段原文\n");
        session.commit_version("一");
        let first = session.versions()[0].id;
        let block = session.blocks()[1].id;
        session.set_text("第一段改了\n\n第二段改了\n");
        assert_eq!(session.block_revisions(block).len(), 1);
        let revision = session.revision();
        assert!(session.restore_block(first, block));
        assert_eq!(session.text(), "第一段改了\n\n第二段原文\n");
        assert!(session.revision() > revision, "preview must refresh");
    }

    #[test]
    fn replace_block_matches_full_set_text() {
        // The preview write-back must land exactly where the old
        // join-everything + set_text path landed, ids included
        // for untouched neighbours.
        let source = "# 标题\n\n第一段。\n\n第二段。\n\n第三段。\n";
        let mut session = Session::default();
        session.set_text(source);
        let ids: Vec<_> = session.blocks().iter().map(|b| b.id).collect();
        assert!(session.replace_block(2, false, "第二段改了。\n\n"));
        assert_eq!(
            session.text(),
            "# 标题\n\n第一段。\n\n第二段改了。\n\n第三段。\n"
        );
        assert_eq!(session.blocks()[0].id, ids[0]);
        assert_eq!(session.blocks()[3].id, ids[3]);
        // Same text again: no change, no revision bump.
        let revision = session.revision();
        assert!(!session.replace_block(2, false, "第二段改了。\n\n"));
        assert_eq!(session.revision(), revision);
        // Split into two paragraphs.
        assert!(session.replace_block(1, false, "甲。\n\n乙。\n\n"));
        assert_eq!(
            session.text(),
            "# 标题\n\n甲。\n\n乙。\n\n第二段改了。\n\n第三段。\n"
        );
        // Delete a paragraph to empty.
        assert!(session.replace_block(1, false, ""));
        assert_eq!(
            session.text(),
            "# 标题\n\n乙。\n\n第二段改了。\n\n第三段。\n"
        );
        // Append slot past the end.
        let end = session.blocks().len();
        assert!(session.replace_block(end, true, "末尾段。\n\n"));
        assert!(session.text().ends_with("第三段。\n末尾段。\n\n"));
        // Insert before an existing block keeps it.
        assert!(session.replace_block(1, true, "插入段。\n\n"));
        assert!(session.text().starts_with("# 标题\n\n插入段。\n\n乙。"));
        // Empty insert is a no-op.
        assert!(!session.replace_block(1, true, ""));
    }

    #[test]
    fn word_count_over_blocks_matches_joined() {
        let mut session = Session::default();
        session.set_text("hello world 你好\n\nwell-known 3.14 don't\n\n第三段 snake_case。\n");
        assert_eq!(
            session.word_count(),
            eirvan_document::word_count(&session.text())
        );
        let text = session.text();
        for range in [0..5, 6..20, 12..40, 0..text.len()] {
            assert_eq!(
                session.word_count_range(range.clone()),
                eirvan_document::word_count_range(&text, range.clone()),
                "range {range:?}"
            );
        }
        assert!(session.text_eq(&text));
        assert!(!session.text_eq("别的"));
        let range = session.block_byte_range(1);
        assert_eq!(&text[range], session.blocks()[1].text.as_ref());
        let end = session.block_byte_range(session.blocks().len());
        assert_eq!(end, text.len()..text.len());
    }

    #[test]
    fn image_refs_parse() {
        let text = "![图](assets/abc.png) 和 ![b](pic/photo.JPG \"标题\") ![图](assets/abc.png) [链接](x.png) ![网](https://a.b/c.webp)";
        assert_eq!(
            image_refs(text),
            vec!["assets/abc.png", "pic/photo.JPG", "https://a.b/c.webp"]
        );
        assert!(is_image_target("assets/abc.PNG"));
        assert!(!is_image_target("assets/doc.pdf"));
        assert!(!is_image_target("noext"));
    }
}
