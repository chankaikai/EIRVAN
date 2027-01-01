//! The `.van` container: a ZIP package holding pure Markdown plus everything
//! Markdown cannot express. See `docs/van-format.md`.

use eirvan_i18n::{t, tf};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::io::{Cursor, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eirvan_annotations::Annotation;
use eirvan_document::{Block, BlockId, TextFormat};
use eirvan_history::{History, content_hash};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const MIMETYPE: &str = "application/vnd.eirvan.van+zip";
pub const FORMAT_MAJOR: u32 = 1;
/// Upper bound on total unpacked size, against decompression bombs.
const MAX_UNPACKED: u64 = 1 << 30;

#[derive(Debug)]
pub enum FormatError {
    Io(std::io::Error),
    Zip(zip::result::ZipError),
    Json(serde_json::Error),
    Invalid(String),
    TooNew(u32),
}

impl std::fmt::Display for FormatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(v0) => write!(
                f,
                "{}",
                t("读写失败：{0}")
                    .to_owned()
                    .replace("{0}", &v0.to_string())
            ),
            Self::Zip(v0) => write!(
                f,
                "{}",
                t("压缩包损坏：{0}")
                    .to_owned()
                    .replace("{0}", &v0.to_string())
            ),
            Self::Json(v0) => write!(
                f,
                "{}",
                t("元数据损坏：{0}")
                    .to_owned()
                    .replace("{0}", &v0.to_string())
            ),
            Self::Invalid(v0) => write!(
                f,
                "{}",
                t("不是有效的 .van 文件：{0}")
                    .to_owned()
                    .replace("{0}", &v0.to_string())
            ),
            Self::TooNew(v0) => write!(
                f,
                "{}",
                t("文件由更新版本的编辑器创建（格式 {0}），请升级后打开")
                    .to_owned()
                    .replace("{0}", &v0.to_string())
            ),
        }
    }
}

impl std::error::Error for FormatError {}

impl From<std::io::Error> for FormatError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<zip::result::ZipError> for FormatError {
    fn from(value: zip::result::ZipError) -> Self {
        Self::Zip(value)
    }
}

impl From<serde_json::Error> for FormatError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

/// Where a deferred entry's bytes still live: the `.van` file on disk
/// (normal open) or the in-memory container (encrypted-folder open).
#[derive(Debug)]
pub enum DeferredSource {
    File(PathBuf),
    Bytes(Arc<Vec<u8>>),
}

impl DeferredSource {
    fn archive(&self) -> Result<ZipArchive<Box<dyn ReadSeek>>, FormatError> {
        match self {
            Self::File(path) => Ok(ZipArchive::new(
                Box::new(std::fs::File::open(path)?) as Box<dyn ReadSeek>
            )?),
            Self::Bytes(bytes) => Ok(ZipArchive::new(Box::new(SharedBytes {
                bytes: bytes.clone(),
                pos: 0,
            }) as Box<dyn ReadSeek>)?),
        }
    }
}

trait ReadSeek: Read + Seek {}
impl<T: Read + Seek> ReadSeek for T {}

/// Read+Seek over shared container bytes without copying them.
struct SharedBytes {
    bytes: Arc<Vec<u8>>,
    pos: u64,
}

impl Read for SharedBytes {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let start = (self.pos as usize).min(self.bytes.len());
        let n = buf.len().min(self.bytes.len() - start);
        buf[..n].copy_from_slice(&self.bytes[start..start + n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for SharedBytes {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        use std::io::SeekFrom;
        let len = self.bytes.len() as i128;
        let next = match pos {
            SeekFrom::Start(n) => n as i128,
            SeekFrom::End(n) => len + n as i128,
            SeekFrom::Current(n) => self.pos as i128 + n as i128,
        };
        if next < 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "seek before start",
            ));
        }
        self.pos = next as u64;
        Ok(self.pos)
    }
}

/// One binary entry (asset or unknown extra). Opening a `.van` does not
/// unpack these: they stay deferred in the container until something
/// actually reads them (image preview, save-as beside `.md`, merge),
/// and saving raw-copies unchanged deferred entries without
/// decompressing them into memory.
#[derive(Clone)]
pub enum Asset {
    Loaded(Vec<u8>),
    Deferred {
        source: Arc<DeferredSource>,
        entry: String,
        size: u64,
    },
}

impl Asset {
    pub fn len(&self) -> u64 {
        match self {
            Self::Loaded(bytes) => bytes.len() as u64,
            Self::Deferred { size, .. } => *size,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn is_deferred(&self) -> bool {
        matches!(self, Self::Deferred { .. })
    }

    /// The entry's bytes, unpacking a deferred entry on first use.
    pub fn bytes(&self) -> Result<Cow<'_, [u8]>, FormatError> {
        match self {
            Self::Loaded(bytes) => Ok(Cow::Borrowed(bytes)),
            Self::Deferred { source, entry, .. } => {
                let mut zip = source.archive()?;
                let mut file = zip.by_name(entry)?;
                let mut data = Vec::with_capacity(file.size() as usize);
                file.read_to_end(&mut data)?;
                Ok(Cow::Owned(data))
            }
        }
    }
}

impl std::fmt::Debug for Asset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Loaded(bytes) => write!(f, "Loaded({} bytes)", bytes.len()),
            Self::Deferred { entry, size, .. } => {
                write!(f, "Deferred({entry}, {size} bytes)")
            }
        }
    }
}

impl PartialEq for Asset {
    fn eq(&self, other: &Self) -> bool {
        match (self.bytes(), other.bytes()) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        }
    }
}

impl From<Vec<u8>> for Asset {
    fn from(bytes: Vec<u8>) -> Self {
        Self::Loaded(bytes)
    }
}

/// Everything a `.van` file contains.
#[derive(Debug, Clone, PartialEq)]
pub struct Package {
    pub document_id: Uuid,
    pub blocks: Vec<Block>,
    /// Used when exporting back to `.md`.
    pub text_format: TextFormat,
    pub annotations: Vec<Annotation>,
    pub history: History,
    /// Keyed by file name under `assets/`; deferred until read.
    pub assets: BTreeMap<String, Asset>,
    /// Entries this version does not understand, written back untouched
    /// (deferred entries raw-copy on save).
    pub extra: BTreeMap<String, Asset>,
    /// History objects not yet unpacked, keyed by content hash.
    /// Materialised into `history.objects` on first history use;
    /// raw-copied on save while untouched.
    pub deferred_history: BTreeMap<String, Asset>,
}

impl Default for Package {
    fn default() -> Self {
        Self {
            document_id: Uuid::new_v4(),
            blocks: Vec::new(),
            text_format: TextFormat::default(),
            annotations: Vec::new(),
            history: History::default(),
            assets: BTreeMap::new(),
            extra: BTreeMap::new(),
            deferred_history: BTreeMap::new(),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    format_major: u32,
    format_minor: u32,
    document_id: Uuid,
    encoding: String,
    line_ending: String,
}

#[derive(Serialize, Deserialize)]
struct BlockEntry {
    id: BlockId,
    hash: String,
}

impl Package {
    pub fn text(&self) -> String {
        let capacity: usize = self.blocks.iter().map(|b| b.text.len()).sum();
        let mut text = String::with_capacity(capacity);
        for block in &self.blocks {
            text.push_str(&block.text);
        }
        text
    }

    /// Allocation-free equality against the concatenated block text;
    /// the keystroke path uses this instead of building the full text.
    pub fn text_eq(&self, other: &str) -> bool {
        let mut rest = other;
        for block in &self.blocks {
            match rest.strip_prefix(&*block.text) {
                Some(tail) => rest = tail,
                None => return false,
            }
        }
        rest.is_empty()
    }

    /// Adds a binary asset and returns its path relative to the document.
    /// Names are content hashes, so identical files are stored once.
    pub fn add_asset(&mut self, bytes: Vec<u8>, extension: &str) -> String {
        let extension: String = extension
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(10)
            .collect::<String>()
            .to_ascii_lowercase();
        let extension = if extension.is_empty() {
            "bin"
        } else {
            &extension
        };
        let name = format!("{}.{extension}", blake3::hash(&bytes).to_hex());
        let path = format!("assets/{name}");
        self.assets.insert(name, Asset::Loaded(bytes));
        path
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>, FormatError> {
        let mut cursor = Cursor::new(Vec::new());
        self.write_to(&mut cursor)?;
        Ok(cursor.into_inner())
    }

    /// Streams the package to `writer` (a temp file on save), so a
    /// `.van` with large assets is never fully materialised in memory.
    /// Unchanged deferred entries are raw-copied from their source
    /// container without decompression.
    pub fn write_to<W: Write + Seek>(&self, writer: W) -> Result<(), FormatError> {
        let mut zip = ZipWriter::new(writer);
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        macro_rules! put {
            ($name:expr, $bytes:expr, $options:expr) => {{
                zip.start_file($name, $options)?;
                zip.write_all($bytes)?;
            }};
        }

        put!("mimetype", MIMETYPE.as_bytes(), stored);
        let manifest = Manifest {
            format_major: FORMAT_MAJOR,
            format_minor: 0,
            document_id: self.document_id,
            encoding: names::encoding(self.text_format.encoding).to_owned(),
            line_ending: names::line_ending(self.text_format.line_ending).to_owned(),
        };
        put!("manifest.json", &json(&manifest)?, deflated);
        put!("document.md", self.text().as_bytes(), deflated);
        let entries: Vec<BlockEntry> = self
            .blocks
            .iter()
            .map(|b| BlockEntry {
                id: b.id,
                hash: content_hash(&b.text),
            })
            .collect();
        put!("meta/blocks.json", &json_compact(&entries)?, deflated);
        put!(
            "meta/annotations.json",
            &json_compact(&self.annotations)?,
            deflated
        );
        put!(
            "history/versions.json",
            &json_compact(&self.history.versions)?,
            deflated
        );
        for (hash, text) in &self.history.objects {
            // Stored, not deflated: one small entry per paragraph, and
            // per-entry deflate dominated save time on large documents.
            // Zip readers do not care; old files stay readable.
            put!(&format!("history/objects/{hash}"), text.as_bytes(), stored);
        }
        // Deferred entries (assets, extra, untouched history objects)
        // raw-copy grouped by source container: opening the source
        // archive per entry re-parses its central directory every
        // time, which is quadratic on a 10k-paragraph document.
        let mut deferred: Vec<(String, &Asset)> = Vec::new();
        for (hash, asset) in &self.deferred_history {
            if !self.history.objects.contains_key(hash) {
                deferred.push((format!("history/objects/{hash}"), asset));
            }
        }
        for (name, asset) in &self.assets {
            match asset {
                // Images and audio are already compressed.
                Asset::Loaded(bytes) => {
                    zip.start_file(format!("assets/{name}"), stored)?;
                    zip.write_all(bytes)?;
                }
                Asset::Deferred { .. } => {
                    deferred.push((format!("assets/{name}"), asset));
                }
            }
        }
        for (name, asset) in &self.extra {
            match asset {
                Asset::Loaded(bytes) => {
                    zip.start_file(name, deflated)?;
                    zip.write_all(bytes)?;
                }
                Asset::Deferred { .. } => deferred.push((name.clone(), asset)),
            }
        }
        write_deferred(&mut zip, deferred)?;
        zip.finish()?;
        Ok(())
    }

    /// Unpacks deferred history objects into `history.objects`,
    /// verifying content hashes. Called before any history use
    /// (restore, revisions, merge); a plain open/edit/save cycle
    /// never pays for it.
    pub fn materialize_history(&mut self) -> Result<(), FormatError> {
        for (hash, asset) in std::mem::take(&mut self.deferred_history) {
            if self.history.objects.contains_key(&hash) {
                continue;
            }
            let data = asset.bytes()?;
            let text = String::from_utf8(data.into_owned())
                .map_err(|_| FormatError::Invalid(t("历史内容损坏").into()))?;
            if content_hash(&text) != hash {
                return Err(FormatError::Invalid(t("历史内容校验失败").into()));
            }
            self.history.objects.insert(hash, Arc::from(text));
        }
        Ok(())
    }

    /// Atomically writes the package to `path` via a same-directory
    /// temp file, streaming (no full in-memory copy).
    pub fn write_atomic(&self, path: &Path) -> Result<(), FormatError> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        // Buffered: a .van has one zip entry per history object, and
        // unbuffered small writes to the temp file dominate save time.
        {
            let mut buffered = std::io::BufWriter::with_capacity(1 << 20, file.as_file_mut());
            self.write_to(&mut buffered)?;
            buffered.flush()?;
        }
        file.as_file().sync_all()?;
        file.persist(path).map_err(|e| FormatError::Io(e.error))?;
        Ok(())
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, FormatError> {
        Self::from_owned_bytes(bytes.to_vec())
    }

    /// Parses an in-memory container (encrypted folder). Assets and
    /// unknown entries stay deferred over the shared container bytes;
    /// only manifest/document/meta/history are unpacked.
    pub fn from_owned_bytes(bytes: Vec<u8>) -> Result<Self, FormatError> {
        let source = Arc::new(DeferredSource::Bytes(Arc::new(bytes)));
        let zip = source.archive()?;
        Self::parse(zip, source)
    }

    /// Opens a `.van` from disk without unpacking assets: only the
    /// manifest, document, block/annotation meta and history are read.
    /// Assets unpack on demand from `path`.
    pub fn from_file(path: &Path) -> Result<Self, FormatError> {
        let source = Arc::new(DeferredSource::File(path.to_owned()));
        let zip = source.archive()?;
        Self::parse(zip, source)
    }

    fn parse(
        mut zip: ZipArchive<Box<dyn ReadSeek>>,
        source: Arc<DeferredSource>,
    ) -> Result<Self, FormatError> {
        // Single pass over entries: manifest/document/meta/history are
        // unpacked, assets and unknown entries are only recorded
        // (deferred) — their data is never read here.
        let mut budget = MAX_UNPACKED;
        let mut small: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        let mut history = History {
            versions: Vec::new(),
            objects: BTreeMap::new(),
        };
        let mut assets = BTreeMap::new();
        let mut extra = BTreeMap::new();
        let mut deferred_history = BTreeMap::new();
        for index in 0..zip.len() {
            let mut file = zip.by_index(index)?;
            if file.is_dir() {
                continue;
            }
            budget = budget
                .checked_sub(file.size())
                .ok_or_else(|| FormatError::Invalid(t("解压后体积超限").into()))?;
            let name = file.name()?.into_owned();
            let size = file.size();
            if let Some(hash) = name.strip_prefix("history/objects/") {
                deferred_history.insert(
                    hash.to_owned(),
                    Asset::Deferred {
                        source: source.clone(),
                        entry: name,
                        size,
                    },
                );
            } else if let Some(asset) = name.strip_prefix("assets/")
                && is_plain_name(asset)
            {
                assets.insert(
                    asset.to_owned(),
                    Asset::Deferred {
                        source: source.clone(),
                        entry: name,
                        size,
                    },
                );
            } else if matches!(
                name.as_str(),
                "mimetype"
                    | "manifest.json"
                    | "document.md"
                    | "meta/blocks.json"
                    | "meta/annotations.json"
                    | "history/versions.json"
            ) {
                let mut data = Vec::with_capacity(size as usize);
                file.read_to_end(&mut data)?;
                small.insert(name, data);
            } else {
                extra.insert(
                    name.clone(),
                    Asset::Deferred {
                        source: source.clone(),
                        entry: name,
                        size,
                    },
                );
            }
        }

        let mut take = |name: &str| -> Result<Vec<u8>, FormatError> {
            small.remove(name).ok_or_else(|| {
                FormatError::Invalid(tf("缺少 {name}", &[("name", name.to_string())]))
            })
        };
        if take("mimetype")?.as_slice() != MIMETYPE.as_bytes() {
            return Err(FormatError::Invalid(t("缺少类型标记").into()));
        }
        let manifest: Manifest = serde_json::from_slice(&take("manifest.json")?)?;
        if manifest.format_major > FORMAT_MAJOR {
            return Err(FormatError::TooNew(manifest.format_major));
        }
        let text = String::from_utf8(take("document.md")?).map_err(|_| {
            FormatError::Invalid(tf(
                "{name} 不是 UTF-8",
                &[("name", "document.md".to_string())],
            ))
        })?;
        let ids: Vec<BlockEntry> = serde_json::from_slice(&take("meta/blocks.json")?)?;
        let annotations = serde_json::from_slice(&take("meta/annotations.json")?)?;
        history.versions = serde_json::from_slice(&take("history/versions.json")?)?;

        // Restore ids by content hash; unmatched blocks get fresh ids.
        let mut known: BTreeMap<&str, std::collections::VecDeque<BlockId>> = BTreeMap::new();
        for entry in &ids {
            known.entry(&entry.hash).or_default().push_back(entry.id);
        }
        let blocks = eirvan_document::split(&text)
            .into_iter()
            .map(|part| Block {
                id: known
                    .get_mut(content_hash(part).as_str())
                    .and_then(|q| q.pop_front())
                    .unwrap_or_default(),
                text: Arc::from(part),
            })
            .collect();

        Ok(Self {
            document_id: manifest.document_id,
            blocks,
            text_format: TextFormat {
                encoding: names::parse_encoding(&manifest.encoding),
                line_ending: names::parse_line_ending(&manifest.line_ending),
            },
            annotations,
            history,
            assets,
            extra,
            deferred_history,
        })
    }
}

/// Raw-copies deferred entries from their source containers, opening
/// each distinct source archive once.
fn write_deferred<W: Write + Seek>(
    zip: &mut ZipWriter<W>,
    entries: Vec<(String, &Asset)>,
) -> Result<(), FormatError> {
    type Grouped = Vec<(Arc<DeferredSource>, Vec<(String, String)>)>;
    let mut by_source: Grouped = Vec::new();
    for (name, asset) in entries {
        let Asset::Deferred { source, entry, .. } = asset else {
            continue;
        };
        match by_source
            .iter_mut()
            .find(|(known, _)| Arc::ptr_eq(known, source))
        {
            Some((_, group)) => group.push((name, entry.clone())),
            None => by_source.push((source.clone(), vec![(name, entry.clone())])),
        }
    }
    for (source, group) in by_source {
        let mut source_zip = source.archive()?;
        for (name, entry) in group {
            let file = source_zip.by_name(&entry)?;
            if entry == name {
                zip.raw_copy_file(file)?;
            } else {
                zip.raw_copy_file_rename(file, &name)?;
            }
        }
    }
    Ok(())
}

/// True for a single path component that is safe to create on Windows.
pub fn is_plain_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// Writes through a temporary file so a crash never leaves a half file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

fn json<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>, FormatError> {
    Ok(serde_json::to_vec_pretty(value)?)
}

/// Compact JSON for large meta (block ids, version refs): pretty
/// printing a 10k-paragraph document's meta measurably slowed saves.
fn json_compact<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>, FormatError> {
    Ok(serde_json::to_vec(value)?)
}

/// Stable on-disk spellings, independent of Rust identifiers.
mod names {
    use eirvan_document::{Encoding, LineEnding};

    const ENCODINGS: [(Encoding, &str); 5] = [
        (Encoding::Utf8, "utf-8"),
        (Encoding::Utf8Bom, "utf-8-bom"),
        (Encoding::Utf16Le, "utf-16le"),
        (Encoding::Utf16Be, "utf-16be"),
        (Encoding::Gb18030, "gb18030"),
    ];

    pub fn encoding(value: Encoding) -> &'static str {
        ENCODINGS
            .iter()
            .find(|(e, _)| *e == value)
            .map_or("utf-8", |(_, n)| n)
    }

    pub fn parse_encoding(name: &str) -> Encoding {
        ENCODINGS
            .iter()
            .find(|(_, n)| *n == name)
            .map_or(Encoding::Utf8, |(e, _)| *e)
    }

    pub fn line_ending(value: LineEnding) -> &'static str {
        match value {
            LineEnding::CrLf => "crlf",
            LineEnding::Lf => "lf",
        }
    }

    pub fn parse_line_ending(name: &str) -> LineEnding {
        match name {
            "lf" => LineEnding::Lf,
            _ => LineEnding::CrLf,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eirvan_document::reconcile;

    #[test]
    fn round_trip_keeps_everything() {
        let mut package = Package::default();
        let link = package.add_asset(vec![1, 2, 3], "PNG");
        package.blocks = reconcile(&[], &format!("# 标题\n\n![图]({link})\n"));
        package.history.commit(&package.blocks, "初版", 1);
        package
            .extra
            .insert("future/data.bin".into(), vec![9].into());
        let mut read = Package::from_bytes(&package.to_bytes().unwrap()).unwrap();
        read.materialize_history().unwrap();
        assert_eq!(read, package);
    }

    #[test]
    fn assets_and_history_stay_deferred_until_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lazy.van");
        let mut package = Package::default();
        let link = package.add_asset(vec![9u8; 100_000], "bin");
        package.blocks = reconcile(&[], &format!("# 标题\n\n[附件]({link})\n"));
        package.history.commit(&package.blocks, "初版", 1);
        package.write_atomic(&path).unwrap();

        let read = Package::from_file(&path).unwrap();
        let name = link.strip_prefix("assets/").unwrap();
        let asset = &read.assets[name];
        assert!(asset.is_deferred(), "open must not unpack assets");
        assert_eq!(asset.len(), 100_000);
        assert_eq!(asset.bytes().unwrap().len(), 100_000);
        assert!(!read.deferred_history.is_empty());
        assert!(read.history.objects.is_empty());
        // Re-saving untouched deferred entries raw-copies them and the
        // result still opens with everything intact.
        let path2 = dir.path().join("lazy2.van");
        read.write_atomic(&path2).unwrap();
        let mut reread = Package::from_file(&path2).unwrap();
        assert_eq!(reread.assets[name].bytes().unwrap().len(), 100_000);
        reread.materialize_history().unwrap();
        assert!(!reread.history.objects.is_empty());
        assert_eq!(reread.text(), read.text());
    }

    #[test]
    fn rejects_other_zips() {
        assert!(Package::from_bytes(b"not a zip").is_err());
    }
}
