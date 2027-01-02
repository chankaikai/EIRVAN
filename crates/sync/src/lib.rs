//! WebDAV sync of the vault (repository) folder.
//!
//! The vault's files are mirrored to a user-configured WebDAV
//! collection (Nextcloud, a NAS, 坚果云-style services, …) in one of
//! three modes: upload, download, or two-way. Change detection is
//! content-based: local files are BLAKE3-hashed, the remote side is
//! listed with PROPFIND (etag + size), and a small state file
//! (kept in the user-data folder, never inside the vault) records
//! the hash/etag pair from the last successful sync of each path.
//!
//! Conflicts — both sides changed since the last sync, or a first
//! sync finds different content at the same path — never lose data:
//! the remote version is downloaded beside the local one as
//! `名称 (冲突-YYYYMMDD-HHMMSS).ext`, the local version stays at the
//! original path, and both are present on both sides afterwards.
//! The report lists every conflict path so the UI can say so plainly.
//!
//! Boundaries, stated honestly:
//! - Deletions are not propagated in any mode: a file deleted on
//!   one side comes back from the other on the next two-way sync.
//!   (Safer for notes; delete on both sides to remove for good.)
//! - The vault's `.eirvan/` metadata folder is not synced, so
//!   colour tags / pins / favourites stay per-device. Encrypted
//!   folders sync as opaque ciphertext blobs, exactly as they sit
//!   on disk; the passphrase never leaves the device.
//! - The password is only ever held in memory by the caller and
//!   sent as HTTP Basic auth to the configured server. This crate
//!   never writes it anywhere. Plain `http://` servers are allowed
//!   (LAN NAS boxes) but Basic auth over http is readable on the
//!   wire — the UI warns and recommends https.
//! - Symlinks inside the vault are skipped, never followed.

pub mod collab;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use eirvan_i18n::{t, tf};
use serde::{Deserialize, Serialize};
use ureq::ResponseExt as _;

/// Largest single file synced (streamed, not held in memory).
pub const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
/// Most files one sync run will consider.
pub const MAX_FILES: usize = 10_000;
/// PROPFIND response cap (a directory listing, not file content).
const MAX_LISTING_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug)]
pub enum SyncError {
    /// Server address / account not usable as entered.
    Config(String),
    /// Network or HTTP failure talking to the server.
    Remote(String),
    /// Local filesystem failure.
    Local(String),
}

impl std::fmt::Display for SyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Config(message) | Self::Remote(message) | Self::Local(message) => {
                write!(f, "{message}")
            }
        }
    }
}

impl std::error::Error for SyncError {}

fn config_err(message: impl Into<String>) -> SyncError {
    SyncError::Config(message.into())
}

fn remote_err(message: impl Into<String>) -> SyncError {
    SyncError::Remote(message.into())
}

/// What the user typed in settings. `password` lives in memory
/// only (the settings file stores server + username, never this).
#[derive(Clone, Debug, Default)]
pub struct WebDavConfig {
    /// Collection URL, e.g. `https://dav.example.com/remote.php/dav/files/me/eirvan`.
    pub server: String,
    pub username: String,
    pub password: String,
}

impl WebDavConfig {
    /// The normalised base URL (trimmed, no trailing slash), or a
    /// plain-language error. Only http/https with a real host.
    pub fn base_url(&self) -> Result<String, SyncError> {
        let server = self.server.trim().trim_end_matches('/');
        let lower = server.to_ascii_lowercase();
        let rest = if let Some(rest) = lower.strip_prefix("https://") {
            rest
        } else if let Some(rest) = lower.strip_prefix("http://") {
            rest
        } else {
            return Err(config_err(t(
                "WebDAV 服务器地址要以 https:// 或 http:// 开头",
            )));
        };
        let host = rest.split(['/', '?', '#']).next().unwrap_or("");
        if host.is_empty() || host.contains('@') || server.contains(['?', '#', ' ']) {
            return Err(config_err(t(
                "WebDAV 服务器地址不正确：填到要同步的那个文件夹的地址，不要带账号密码或问号参数",
            )));
        }
        if self.username.trim().is_empty() {
            return Err(config_err(t("WebDAV 账号还没填")));
        }
        if self.password.is_empty() {
            return Err(config_err(t(
                "WebDAV 密码还没填（密码只保存在本次运行的内存里，重启后要重新输入）",
            )));
        }
        Ok(server.to_owned())
    }

    /// True when the password would cross the wire readable.
    pub fn is_plain_http(&self) -> bool {
        self.server
            .trim()
            .to_ascii_lowercase()
            .starts_with("http://")
    }
}

/// Which direction a sync run moves files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncMode {
    /// Local wins: upload new/changed local files.
    Upload,
    /// Remote wins: download new/changed remote files.
    Download,
    /// Both directions, conflicts keep both copies.
    TwoWay,
}

impl SyncMode {
    pub fn label(self) -> &'static str {
        match self {
            SyncMode::Upload => t("上传到 WebDAV"),
            SyncMode::Download => t("从 WebDAV 下载"),
            SyncMode::TwoWay => t("WebDAV 双向同步"),
        }
    }
}

/// Outcome of one sync run, for the status bar / settings line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncReport {
    pub uploaded: usize,
    pub downloaded: usize,
    pub unchanged: usize,
    /// Vault-relative paths that conflicted (both copies kept).
    pub conflicts: Vec<String>,
    /// Per-file failures; the run continued past them.
    pub errors: Vec<String>,
}

impl SyncReport {
    /// One-line summary in the UI language.
    pub fn summary(&self, mode: SyncMode) -> String {
        let mut text = tf(
            "{mode}完成：上传 {up} 个，下载 {down} 个，无变化 {same} 个",
            &[
                ("mode", mode.label().to_owned()),
                ("up", self.uploaded.to_string()),
                ("down", self.downloaded.to_string()),
                ("same", self.unchanged.to_string()),
            ],
        );
        if !self.conflicts.is_empty() {
            text.push_str(&tf(
                "；{count} 个文件两边都改过，已保留双份（冲突副本在原文件旁边）：{paths}",
                &[
                    ("count", self.conflicts.len().to_string()),
                    ("paths", self.conflicts.join("、")),
                ],
            ));
        }
        if !self.errors.is_empty() {
            text.push_str(&tf(
                "；{count} 个文件失败：{first}",
                &[
                    ("count", self.errors.len().to_string()),
                    ("first", self.errors[0].clone()),
                ],
            ));
        }
        text
    }
}

/// State-file name for one (server, vault) pair, so switching
/// servers or vaults never mixes up the last-sync records. The
/// file itself lives in the user-data folder (caller decides).
pub fn state_file_name(server: &str, vault: &Path) -> String {
    let key = format!("{}\n{}", server.trim(), vault.display());
    format!(
        "webdav-{}.json",
        &blake3::hash(key.as_bytes()).to_hex()[..16]
    )
}

// ---- Last-sync state ----

#[derive(Clone, Debug, Serialize, Deserialize)]
struct BaseEntry {
    /// BLAKE3 hex of the content at last sync.
    hash: String,
    size: u64,
    /// Remote etag at last sync, when the server gave one.
    #[serde(default)]
    etag: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct SyncState {
    #[serde(default)]
    files: BTreeMap<String, BaseEntry>,
}

impl SyncState {
    fn load(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save(&self, path: &Path) -> Result<(), SyncError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                SyncError::Local(tf("同步状态保存失败：{error}", &[("error", e.to_string())]))
            })?;
        }
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| SyncError::Local(e.to_string()))?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, bytes)
            .and_then(|()| std::fs::rename(&tmp, path))
            .map_err(|e| {
                SyncError::Local(tf("同步状态保存失败：{error}", &[("error", e.to_string())]))
            })
    }
}

// ---- Local scan ----

#[derive(Clone)]
struct LocalFile {
    size: u64,
    hash: String,
}

/// Vault-relative path with `/` separators (the sync key space).
fn rel_key(vault: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(vault).ok()?;
    let mut parts = Vec::new();
    for part in rel.components() {
        match part {
            std::path::Component::Normal(os) => parts.push(os.to_string_lossy().into_owned()),
            _ => return None,
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

fn hash_file(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

/// Every syncable local file: recursive, `.eirvan/` excluded,
/// symlinks skipped. Also returns the directory keys (for MKCOL).
fn scan_local(vault: &Path) -> Result<(BTreeMap<String, LocalFile>, BTreeSet<String>), SyncError> {
    let mut files = BTreeMap::new();
    let mut dirs = BTreeSet::new();
    let mut stack = vec![vault.to_owned()];
    while let Some(dir) = stack.pop() {
        let entries = std::fs::read_dir(&dir).map_err(|e| {
            SyncError::Local(tf("读仓库文件夹失败：{error}", &[("error", e.to_string())]))
        })?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_symlink() {
                continue;
            }
            let Some(key) = rel_key(vault, &path) else {
                continue;
            };
            if key == ".eirvan" || key.starts_with(".eirvan/") {
                continue;
            }
            if path.is_dir() {
                dirs.insert(key);
                stack.push(path);
            } else if path.is_file() {
                if files.len() >= MAX_FILES {
                    return Err(config_err(tf(
                        "仓库文件超过 {max} 个，本次同步中止（先拆分仓库再同步）",
                        &[("max", MAX_FILES.to_string())],
                    )));
                }
                let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                let hash = hash_file(&path).map_err(|e| {
                    SyncError::Local(tf(
                        "读文件 {path} 失败：{error}",
                        &[("path", key.clone()), ("error", e.to_string())],
                    ))
                })?;
                files.insert(key, LocalFile { size, hash });
            }
        }
    }
    Ok((files, dirs))
}

fn local_path(vault: &Path, key: &str) -> PathBuf {
    let mut path = vault.to_owned();
    for part in key.split('/') {
        path.push(part);
    }
    path
}

/// `笔记.md` → `笔记 (冲突-20261231-235959).md`, uniquified.
fn conflict_key(key: &str, stamp: &str, taken: &BTreeSet<String>) -> String {
    let (dir, name) = match key.rsplit_once('/') {
        Some((dir, name)) => (format!("{dir}/"), name),
        None => (String::new(), key),
    };
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem, format!(".{ext}")),
        _ => (name, String::new()),
    };
    let mut candidate = format!("{dir}{stem} (冲突-{stamp}){ext}");
    let mut suffix = 2;
    while taken.contains(&candidate) {
        candidate = format!("{dir}{stem} (冲突-{stamp}-{suffix}){ext}");
        suffix += 1;
    }
    candidate
}

/// UTC `YYYYMMDD-HHMMSS` from the epoch (no date crate here).
fn conflict_stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    // Civil-from-days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}{:02}",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60
    )
}

// ---- URL / auth helpers (no extra dependencies) ----

/// Percent-encodes one path segment (RFC 3986 unreserved kept).
fn encode_segment(segment: &str) -> String {
    let mut out = String::new();
    for byte in segment.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn encode_key(key: &str) -> String {
    key.split('/')
        .map(encode_segment)
        .collect::<Vec<_>>()
        .join("/")
}

/// Percent-decodes a href path; `+` stays a plus (path, not query).
fn decode_path(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(value) = u8::from_str_radix(&path[i + 1..i + 3], 16)
        {
            out.push(value);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn base64(input: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in input.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        out.push(TABLE[(b[0] >> 2) as usize] as char);
        out.push(TABLE[(((b[0] & 3) << 4) | (b[1] >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(((b[1] & 15) << 2) | (b[2] >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(b[2] & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

// ---- WebDAV client over ureq ----

struct RemoteFile {
    size: u64,
    etag: Option<String>,
}

struct Client {
    agent: ureq::Agent,
    base: String,
    /// Path part of `base`, for stripping href prefixes.
    base_path: String,
    auth: String,
}

impl Client {
    fn new(config: &WebDavConfig) -> Result<Self, SyncError> {
        let base = config.base_url()?;
        let base_path = base
            .splitn(4, '/')
            .nth(3)
            .map(|path| format!("/{path}"))
            .unwrap_or_default();
        let agent = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                // Status codes are data here (404/405/207 matter),
                // not transport errors.
                .http_status_as_error(false)
                // PROPFIND/MKCOL are WebDAV methods; ureq
                // rejects non-standard methods unless allowed.
                .allow_non_standard_methods(true)
                .timeout_global(Some(Duration::from_secs(600)))
                .build(),
        );
        Ok(Self {
            agent,
            base,
            base_path,
            auth: format!(
                "Basic {}",
                base64(format!("{}:{}", config.username.trim(), config.password).as_bytes())
            ),
        })
    }

    fn url(&self, key: &str) -> String {
        if key.is_empty() {
            format!("{}/", self.base)
        } else {
            format!("{}/{}", self.base, encode_key(key))
        }
    }

    fn request(
        &self,
        method: &str,
        key: &str,
        headers: &[(&str, &str)],
        body: impl ureq::AsSendBody,
    ) -> Result<(u16, Option<String>, Vec<u8>), SyncError> {
        let method = ureq::http::Method::from_bytes(method.as_bytes())
            .map_err(|_| remote_err("内部错误：HTTP 方法"))?;
        let mut builder = ureq::http::Request::builder()
            .method(method)
            .uri(self.url(key))
            .header("authorization", &self.auth)
            .header("user-agent", "EIRVAN WebDAV sync");
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let request = builder
            .body(body)
            .map_err(|e| remote_err(tf("请求组装失败：{error}", &[("error", e.to_string())])))?;
        let mut response = self.agent.run(request).map_err(|e| {
            remote_err(tf(
                "连不上 WebDAV 服务器：{error}",
                &[("error", e.to_string())],
            ))
        })?;
        let status = response.status().as_u16();
        let etag = response
            .headers()
            .get("etag")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let mut bytes = Vec::new();
        response
            .body_mut()
            .with_config()
            .limit(MAX_LISTING_BYTES)
            .reader()
            .read_to_end(&mut bytes)
            .map_err(|e| {
                remote_err(tf("读服务器响应失败：{error}", &[("error", e.to_string())]))
            })?;
        Ok((status, etag, bytes))
    }

    fn check(&self, status: u16, what: &str) -> Result<(), SyncError> {
        match status {
            200..=299 => Ok(()),
            401 | 403 => Err(remote_err(t(
                "WebDAV 账号或密码不对（服务器拒绝登录），检查设置里的账号密码",
            ))),
            404 => Err(remote_err(tf(
                "服务器上找不到这个地址（404）：{what}，检查服务器地址是不是填到了要同步的文件夹",
                &[("what", what.to_owned())],
            ))),
            _ => Err(remote_err(tf(
                "WebDAV 服务器返回 {status}：{what}",
                &[("status", status.to_string()), ("what", what.to_owned())],
            ))),
        }
    }

    /// PROPFIND Depth:1 on one collection. Returns (files, dirs)
    /// keyed vault-relative; the collection itself is excluded.
    fn list_dir(
        &self,
        key: &str,
    ) -> Result<(BTreeMap<String, RemoteFile>, BTreeSet<String>), SyncError> {
        let body = br#"<?xml version="1.0" encoding="utf-8"?><propfind xmlns="DAV:"><prop><resourcetype/><getcontentlength/><getetag/></prop></propfind>"#.to_vec();
        let (status, _, bytes) = self.request(
            "PROPFIND",
            key,
            &[("depth", "1"), ("content-type", "application/xml")],
            body,
        )?;
        if status == 404 && !key.is_empty() {
            return Ok((BTreeMap::new(), BTreeSet::new()));
        }
        self.check(status, &self.url(key))?;
        Ok(parse_multistatus(&bytes, &self.base_path, key))
    }

    /// Recursive remote listing (files + dirs), Depth:1 walk so
    /// servers without Depth:infinity still work.
    fn list_all(&self) -> Result<(BTreeMap<String, RemoteFile>, BTreeSet<String>), SyncError> {
        let mut files = BTreeMap::new();
        let mut dirs = BTreeSet::new();
        let mut queue = vec![String::new()];
        while let Some(dir) = queue.pop() {
            let (found_files, found_dirs) = self.list_dir(&dir)?;
            for (key, file) in found_files {
                if key == ".eirvan" || key.starts_with(".eirvan/") {
                    continue;
                }
                files.insert(key, file);
                if files.len() > MAX_FILES {
                    return Err(config_err(tf(
                        "服务器上文件超过 {max} 个，本次同步中止",
                        &[("max", MAX_FILES.to_string())],
                    )));
                }
            }
            for key in found_dirs {
                if key == ".eirvan" || key.starts_with(".eirvan/") {
                    continue;
                }
                if dirs.insert(key.clone()) {
                    queue.push(key);
                }
            }
        }
        Ok((files, dirs))
    }

    fn ensure_dir(&self, key: &str) -> Result<(), SyncError> {
        if key.is_empty() {
            return Ok(());
        }
        // Create parents first; 405/301 mean "already there".
        let mut current = String::new();
        for part in key.split('/') {
            if !current.is_empty() {
                current.push('/');
            }
            current.push_str(part);
            let (status, _, _) = self.request("MKCOL", &current, &[], Vec::new())?;
            if !matches!(status, 200..=299 | 301 | 405) {
                self.check(status, &current)?;
            }
        }
        Ok(())
    }

    fn upload(&self, vault: &Path, key: &str) -> Result<Option<String>, SyncError> {
        if let Some((parent, _)) = key.rsplit_once('/') {
            self.ensure_dir(parent)?;
        }
        let path = local_path(vault, key);
        let file = std::fs::File::open(&path).map_err(|e| {
            SyncError::Local(tf(
                "读文件 {path} 失败：{error}",
                &[("path", key.to_owned()), ("error", e.to_string())],
            ))
        })?;
        // Streamed from disk, never held whole in memory.
        let (status, etag, _) = self.request("PUT", key, &[], file)?;
        self.check(status, key)?;
        Ok(etag)
    }

    /// Downloads to a local path (parent dirs created), returning
    /// the content hash. Written via a temp sibling then renamed,
    /// so an interrupted download never truncates the original.
    fn download(&self, key: &str, dest: &Path) -> Result<String, SyncError> {
        let method = ureq::http::Method::GET;
        let request = ureq::http::Request::builder()
            .method(method)
            .uri(self.url(key))
            .header("authorization", &self.auth)
            .header("user-agent", "EIRVAN WebDAV sync")
            .body(Vec::new())
            .map_err(|e| remote_err(e.to_string()))?;
        let mut response = self.agent.run(request).map_err(|e| {
            remote_err(tf(
                "连不上 WebDAV 服务器：{error}",
                &[("error", e.to_string())],
            ))
        })?;
        self.check(response.status().as_u16(), key)?;
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| SyncError::Local(e.to_string()))?;
        }
        let tmp = dest.with_extension("eirvan-download-tmp");
        let mut reader = response
            .body_mut()
            .with_config()
            .limit(MAX_FILE_BYTES + 1)
            .reader();
        let mut file = std::fs::File::create(&tmp).map_err(|e| SyncError::Local(e.to_string()))?;
        let copied = std::io::copy(&mut reader, &mut file).map_err(|e| {
            remote_err(tf(
                "下载 {path} 中断：{error}",
                &[("path", key.to_owned()), ("error", e.to_string())],
            ))
        })?;
        drop(file);
        if copied > MAX_FILE_BYTES {
            let _ = std::fs::remove_file(&tmp);
            return Err(config_err(tf(
                "{path} 超过单文件同步上限 512 MiB，已跳过",
                &[("path", key.to_owned())],
            )));
        }
        std::fs::rename(&tmp, dest).map_err(|e| SyncError::Local(e.to_string()))?;
        hash_file(dest).map_err(|e| SyncError::Local(e.to_string()))
    }
}

/// Tolerant multistatus scan: namespace prefixes vary by server
/// (`d:`, `D:`, `lp1:`…), so match on local names. Hrefs may be
/// absolute URLs or absolute paths, percent-encoded either way.
fn parse_multistatus(
    bytes: &[u8],
    base_path: &str,
    listed_key: &str,
) -> (BTreeMap<String, RemoteFile>, BTreeSet<String>) {
    let text = String::from_utf8_lossy(bytes);
    let mut files = BTreeMap::new();
    let mut dirs = BTreeSet::new();
    // Split into <response> blocks by local name.
    let mut rest = text.as_ref();
    while let Some(start) = find_local_tag(rest, "response") {
        let after = &rest[start..];
        let end = after
            .find("</")
            .and_then(|_| {
                // Find the closing response tag.
                let mut search = after;
                let mut offset = 0;
                loop {
                    let close = search.find("</")?;
                    let tail = &search[close + 2..];
                    let name_end = tail.find(['>', ' ']).unwrap_or(tail.len());
                    let name = &tail[..name_end];
                    if name.rsplit(':').next() == Some("response") {
                        return Some(offset + close);
                    }
                    offset += close + 2;
                    search = &search[close + 2..];
                }
            })
            .unwrap_or(after.len());
        let block = &after[..end];
        rest = &after[end.min(after.len())..];
        let Some(href) = tag_text(block, "href") else {
            continue;
        };
        let Some(key) = href_key(&href, base_path) else {
            continue;
        };
        if key.is_empty() || key == listed_key {
            continue;
        }
        let is_dir = block.contains("collection");
        if is_dir {
            dirs.insert(key);
        } else {
            let size = tag_text(block, "getcontentlength")
                .and_then(|value| value.trim().parse().ok())
                .unwrap_or(0);
            let etag = tag_text(block, "getetag").map(|value| value.trim().to_owned());
            files.insert(key, RemoteFile { size, etag });
        }
    }
    (files, dirs)
}

/// Byte offset of `<prefix:local` or `<local` opening a tag.
fn find_local_tag(text: &str, local: &str) -> Option<usize> {
    let mut search = text;
    let mut offset = 0;
    while let Some(open) = search.find('<') {
        let tail = &search[open + 1..];
        if tail.starts_with('/') || tail.starts_with('?') || tail.starts_with('!') {
            offset += open + 1;
            search = &search[open + 1..];
            continue;
        }
        let name_end = tail.find(['>', ' ', '/']).unwrap_or(tail.len());
        let name = &tail[..name_end];
        if name.rsplit(':').next() == Some(local) {
            return Some(offset + open);
        }
        offset += open + 1;
        search = &search[open + 1..];
    }
    None
}

/// Text inside the first `<prefix:local>…</prefix:local>`.
fn tag_text(block: &str, local: &str) -> Option<String> {
    let start = find_local_tag(block, local)?;
    let after = &block[start..];
    let open_end = after.find('>')?;
    if after[..open_end].ends_with('/') {
        return Some(String::new());
    }
    let inner = &after[open_end + 1..];
    let close = inner.find("</")?;
    Some(xml_unescape(&inner[..close]))
}

fn xml_unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Href → vault-relative key: strip scheme+host, strip the base
/// collection path, percent-decode, drop trailing slash. Hrefs
/// outside the base collection are ignored (None).
fn href_key(href: &str, base_path: &str) -> Option<String> {
    let href = href.trim();
    let path = if let Some(rest) = href
        .strip_prefix("https://")
        .or_else(|| href.strip_prefix("http://"))
    {
        match rest.find('/') {
            Some(index) => &rest[index..],
            None => "/",
        }
    } else {
        href
    };
    let path = path.trim_end_matches('/');
    let decoded_base = decode_path(base_path.trim_end_matches('/'));
    let decoded = decode_path(path);
    let rel = if decoded_base.is_empty() {
        decoded.trim_start_matches('/').to_owned()
    } else if decoded == decoded_base {
        String::new()
    } else {
        decoded
            .strip_prefix(&format!("{decoded_base}/"))?
            .to_owned()
    };
    // Never let a hostile listing escape the vault.
    if rel
        .split('/')
        .any(|part| part == ".." || part.is_empty() && !rel.is_empty())
    {
        return None;
    }
    Some(rel)
}

// ---- Web clipping fetch ----

/// Largest page the clipper will download.
pub const MAX_CLIP_BYTES: u64 = 8 * 1024 * 1024;

/// Fetches one web page's HTML for clipping. http/https only,
/// 30 s timeout, size-capped, redirects followed by ureq. The
/// caller converts HTML to Markdown natively (no webview, no JS:
/// JS-rendered pages clip to their static HTML, said in the guide).
pub fn fetch_web_page(url: &str) -> Result<String, SyncError> {
    fetch_web_page_final(url).map(|(_, html)| html)
}

/// Like [`fetch_web_page`] but also returns the final URL after
/// redirects, so relative links/images and site rules resolve
/// against where the page actually landed (short links, Sina
/// redirects), not the pasted address.
pub fn fetch_web_page_final(url: &str) -> Result<(String, String), SyncError> {
    let lower = url.to_ascii_lowercase();
    if !lower.starts_with("https://") && !lower.starts_with("http://") {
        return Err(config_err(t("剪藏地址要以 https:// 或 http:// 开头")));
    }
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .proxy(system_proxy())
            .timeout_global(Some(Duration::from_secs(30)))
            .build(),
    );
    let request = ureq::http::Request::builder()
        .method(ureq::http::Method::GET)
        .uri(url)
        // A plain browser UA: several news sites serve a stub
        // shell (title only, no article) to unknown agents.
        .header(
            "user-agent",
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36",
        )
        .header(
            "accept",
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        )
        .header("accept-language", "zh-CN,zh;q=0.9,en;q=0.8")
        .body(Vec::new())
        .map_err(|e| remote_err(tf("请求组装失败：{error}", &[("error", e.to_string())])))?;
    let mut response = agent
        .run(request)
        .map_err(|e| remote_err(tf("打开网页失败：{error}", &[("error", e.to_string())])))?;
    let status = response.status().as_u16();
    if !(200..=299).contains(&status) {
        return Err(remote_err(tf(
            "网页返回 {status}，剪藏不了（可能要登录或被网站拦了）",
            &[("status", status.to_string())],
        )));
    }
    let mut bytes = Vec::new();
    response
        .body_mut()
        .with_config()
        .limit(MAX_CLIP_BYTES)
        .reader()
        .read_to_end(&mut bytes)
        .map_err(|e| remote_err(tf("读网页失败：{error}", &[("error", e.to_string())])))?;
    let final_url = response.get_uri().to_string();
    Ok((final_url, decode_html_bytes(&bytes)))
}

/// Download one clipped image (http/https only, 16 MiB cap,
/// page as Referer — many CDNs 403 without it). Returns the
/// bytes and the response content type for extension choice.
pub fn fetch_clip_image(url: &str, referer: &str) -> Result<(Vec<u8>, String), SyncError> {
    let lower = url.to_ascii_lowercase();
    if !lower.starts_with("https://") && !lower.starts_with("http://") {
        return Err(config_err(t("图片地址要以 https:// 或 http:// 开头")));
    }
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .proxy(system_proxy())
            .timeout_global(Some(Duration::from_secs(30)))
            .build(),
    );
    let request = ureq::http::Request::builder()
        .method(ureq::http::Method::GET)
        .uri(url)
        .header(
            "user-agent",
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36",
        )
        .header("accept", "image/avif,image/webp,image/png,image/jpeg,image/gif,image/svg+xml,*/*;q=0.8")
        .header("referer", referer)
        .body(Vec::new())
        .map_err(|e| remote_err(tf("请求组装失败：{error}", &[("error", e.to_string())])))?;
    let mut response = agent
        .run(request)
        .map_err(|e| remote_err(tf("下载图片失败：{error}", &[("error", e.to_string())])))?;
    let status = response.status().as_u16();
    if !(200..=299).contains(&status) {
        return Err(remote_err(tf(
            "图片返回 {status}",
            &[("status", status.to_string())],
        )));
    }
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let mut bytes = Vec::new();
    response
        .body_mut()
        .with_config()
        .limit(16 * 1024 * 1024)
        .reader()
        .read_to_end(&mut bytes)
        .map_err(|e| remote_err(tf("读图片失败：{error}", &[("error", e.to_string())])))?;
    if bytes.is_empty() {
        return Err(remote_err(t("图片是空的")));
    }
    Ok((bytes, content_type))
}

/// System proxy (env, else Windows WinINET registry) so
/// clipping works where direct connections are blocked.
/// Cached for 60s: the registry lookup spawns `reg.exe` twice,
/// and doing that on every fetch/heartbeat is exactly the kind
/// of background process churn users see as a console flash.
fn system_proxy() -> Option<ureq::Proxy> {
    if let Some(proxy) = ureq::Proxy::try_from_env() {
        return Some(proxy);
    }
    static CACHE: std::sync::Mutex<Option<(std::time::Instant, Option<String>)>> =
        std::sync::Mutex::new(None);
    if let Ok(cache) = CACHE.lock()
        && let Some((at, url)) = &*cache
        && at.elapsed() < Duration::from_secs(60)
    {
        return url.as_deref().and_then(|url| ureq::Proxy::new(url).ok());
    }
    let url = windows_proxy_url();
    if let Ok(mut cache) = CACHE.lock() {
        *cache = Some((std::time::Instant::now(), url.clone()));
    }
    url.as_deref().and_then(|url| ureq::Proxy::new(url).ok())
}

#[cfg(windows)]
fn windows_proxy_url() -> Option<String> {
    use std::os::windows::process::CommandExt as _;
    let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings";
    let query = |value: &str| -> Option<String> {
        let out = std::process::Command::new("reg")
            .args(["query", key, "/v", value])
            // CREATE_NO_WINDOW: never flash a console.
            .creation_flags(0x0800_0000)
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        text.lines()
            .find(|line| line.contains(value))
            .and_then(|line| line.split_whitespace().last())
            .map(str::to_owned)
    };
    if !query("ProxyEnable")?.trim_end().ends_with("0x1") {
        return None;
    }
    proxy_server_to_url(&query("ProxyServer")?)
}

#[cfg(not(windows))]
fn windows_proxy_url() -> Option<String> {
    None
}

/// `127.0.0.1:7890` or
/// `http=127.0.0.1:7890;https=127.0.0.1:7890;socks=127.0.0.1:7891`.
/// The old clipper copy only understood `https=` and otherwise
/// fed the whole `http=...;socks=...` string to the proxy
/// parser, which failed and silently went direct.
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn proxy_server_to_url(server: &str) -> Option<String> {
    let server = server.trim();
    if server.is_empty() {
        return None;
    }
    if !server.contains('=') {
        return Some(format!("http://{server}"));
    }
    let mut http = None;
    let mut socks = None;
    for part in server.split(';') {
        let Some((kind, addr)) = part.split_once('=') else {
            continue;
        };
        match kind.trim().to_ascii_lowercase().as_str() {
            "https" => return Some(format!("http://{}", addr.trim())),
            "http" => http = Some(addr.trim().to_owned()),
            "socks" => socks = Some(addr.trim().to_owned()),
            _ => {}
        }
    }
    http.map(|addr| format!("http://{addr}"))
        .or_else(|| socks.map(|addr| format!("socks5://{addr}")))
}

/// Charset-aware HTML decoding, shared with playlist extraction.
pub fn decode_html_bytes(bytes: &[u8]) -> String {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]).to_ascii_lowercase();
    if let Some(at) = head.find("charset") {
        let rest = &head[at + 7..];
        let declared: String = rest
            .trim_start_matches(['=', ' ', '"', '\''])
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if declared.starts_with("gb") || declared.contains("gbk") || declared.contains("gb2312") {
            return decode_gb18030(bytes);
        }
        if declared.contains("utf-8") || declared.contains("utf8") {
            return String::from_utf8_lossy(bytes).into_owned();
        }
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => decode_gb18030(bytes),
    }
}

fn decode_gb18030(bytes: &[u8]) -> String {
    encoding_rs::GB18030.decode(bytes).0.into_owned()
}

// ---- Sync engine ----

/// Checks the server answers PROPFIND and the account logs in.
/// Creates the base collection when the server allows it and it
/// does not exist yet (first use), so a fresh folder just works.
pub fn test_connection(config: &WebDavConfig) -> Result<(), SyncError> {
    let client = Client::new(config)?;
    let body = br#"<?xml version="1.0" encoding="utf-8"?><propfind xmlns="DAV:"><prop><resourcetype/></prop></propfind>"#.to_vec();
    let (status, _, _) = client.request(
        "PROPFIND",
        "",
        &[("depth", "0"), ("content-type", "application/xml")],
        body,
    )?;
    if status == 404 {
        // Maybe the collection simply does not exist yet: MKCOL
        // the base path itself (parents must exist on the server).
        let (mk_status, _, _) = client.request("MKCOL", "", &[], Vec::new())?;
        if matches!(mk_status, 200..=299 | 405) {
            return Ok(());
        }
        return Err(remote_err(t(
            "服务器上没有这个文件夹，也建不了：先在网盘里建好文件夹，再把它的地址填进来",
        )));
    }
    client.check(status, &client.base)
}

/// Whether the remote copy changed since the base record. Etag
/// decides when both sides have one; size is the fallback.
fn remote_changed(remote: &RemoteFile, base: Option<&BaseEntry>) -> bool {
    match base {
        None => true,
        Some(base) => match (&remote.etag, &base.etag) {
            (Some(now), Some(then)) => now != then,
            _ => remote.size != base.size,
        },
    }
}

/// Runs one sync of `vault` against the configured collection.
/// `state_file` is where last-sync records live (user-data folder).
/// Per-file failures are collected in the report, not fatal;
/// connection/config failures abort before anything moves.
pub fn sync_vault(
    vault: &Path,
    config: &WebDavConfig,
    mode: SyncMode,
    state_file: &Path,
) -> Result<SyncReport, SyncError> {
    if !vault.is_dir() {
        return Err(config_err(t("还没有打开仓库文件夹，先打开仓库再同步")));
    }
    let client = Client::new(config)?;
    test_connection(config)?;
    let (mut local, _local_dirs) = scan_local(vault)?;
    let (remote, _remote_dirs) = client.list_all()?;
    let state = SyncState::load(state_file);
    let mut report = SyncReport::default();
    let mut new_state = SyncState::default();
    let stamp = conflict_stamp();
    let mut taken: BTreeSet<String> = local.keys().cloned().collect();
    taken.extend(remote.keys().cloned());

    let keys: BTreeSet<String> = local.keys().chain(remote.keys()).cloned().collect();
    for key in keys {
        let base = state.files.get(&key);
        match (local.get(&key), remote.get(&key)) {
            (Some(local_file), None) => {
                // Local only.
                if mode == SyncMode::Download {
                    // Download never deletes local files.
                    report.unchanged += 1;
                    if let Some(base) = base {
                        new_state.files.insert(key.clone(), base.clone());
                    }
                    continue;
                }
                if local_file.size > MAX_FILE_BYTES {
                    report.errors.push(tf(
                        "{path} 超过单文件同步上限 512 MiB，已跳过",
                        &[("path", key.clone())],
                    ));
                    continue;
                }
                match client.upload(vault, &key) {
                    Ok(etag) => {
                        report.uploaded += 1;
                        new_state.files.insert(
                            key.clone(),
                            BaseEntry {
                                hash: local_file.hash.clone(),
                                size: local_file.size,
                                etag,
                            },
                        );
                    }
                    Err(error) => report.errors.push(error.to_string()),
                }
            }
            (None, Some(remote_file)) => {
                // Remote only.
                if mode == SyncMode::Upload {
                    report.unchanged += 1;
                    if let Some(base) = base {
                        new_state.files.insert(key.clone(), base.clone());
                    }
                    continue;
                }
                if remote_file.size > MAX_FILE_BYTES {
                    report.errors.push(tf(
                        "{path} 超过单文件同步上限 512 MiB，已跳过",
                        &[("path", key.clone())],
                    ));
                    continue;
                }
                let dest = local_path(vault, &key);
                match client.download(&key, &dest) {
                    Ok(hash) => {
                        report.downloaded += 1;
                        new_state.files.insert(
                            key.clone(),
                            BaseEntry {
                                hash,
                                size: remote_file.size,
                                etag: remote_file.etag.clone(),
                            },
                        );
                    }
                    Err(error) => report.errors.push(error.to_string()),
                }
            }
            (Some(local_file), Some(remote_file)) => {
                let local_changed = base.is_none_or(|base| base.hash != local_file.hash);
                let remote_is_changed = remote_changed(remote_file, base);
                if !local_changed && !remote_is_changed {
                    report.unchanged += 1;
                    new_state.files.insert(
                        key.clone(),
                        BaseEntry {
                            hash: local_file.hash.clone(),
                            size: local_file.size,
                            etag: remote_file.etag.clone(),
                        },
                    );
                    continue;
                }
                // Decide direction; both-changed (or first sync
                // with different sizes) is a conflict: keep both.
                let conflict = local_changed && remote_is_changed;
                if conflict && local_file.size == remote_file.size {
                    // Same size might be same content (first sync
                    // of an already-mirrored vault): compare hashes
                    // before manufacturing a conflict copy.
                    let probe = local_path(vault, &key).with_extension("eirvan-probe-tmp");
                    match client.download(&key, &probe) {
                        Ok(hash) => {
                            let _ = std::fs::remove_file(&probe);
                            if hash == local_file.hash {
                                report.unchanged += 1;
                                new_state.files.insert(
                                    key.clone(),
                                    BaseEntry {
                                        hash,
                                        size: local_file.size,
                                        etag: remote_file.etag.clone(),
                                    },
                                );
                                continue;
                            }
                        }
                        Err(error) => {
                            report.errors.push(error.to_string());
                            continue;
                        }
                    }
                }
                if conflict {
                    let local_file = local_file.clone();
                    match keep_both(
                        &client,
                        vault,
                        &key,
                        &local_file,
                        mode,
                        &stamp,
                        &mut taken,
                        &mut local,
                    ) {
                        Ok((conflict, entry)) => {
                            report.conflicts.push(key.clone());
                            report.downloaded += 1;
                            report.uploaded += 1;
                            new_state.files.insert(key.clone(), entry);
                            new_state.files.insert(conflict.0, conflict.1);
                        }
                        Err(error) => report.errors.push(error.to_string()),
                    }
                    continue;
                }
                // One side changed: mode picks the winner; in
                // two-way the changed side wins.
                let upload_wins = match mode {
                    SyncMode::Upload => true,
                    SyncMode::Download => false,
                    SyncMode::TwoWay => local_changed,
                };
                if upload_wins {
                    if !local_changed && mode != SyncMode::Upload {
                        report.unchanged += 1;
                        continue;
                    }
                    match client.upload(vault, &key) {
                        Ok(etag) => {
                            report.uploaded += 1;
                            new_state.files.insert(
                                key.clone(),
                                BaseEntry {
                                    hash: local_file.hash.clone(),
                                    size: local_file.size,
                                    etag: etag.or_else(|| remote_file.etag.clone()),
                                },
                            );
                        }
                        Err(error) => report.errors.push(error.to_string()),
                    }
                } else {
                    let dest = local_path(vault, &key);
                    match client.download(&key, &dest) {
                        Ok(hash) => {
                            report.downloaded += 1;
                            new_state.files.insert(
                                key.clone(),
                                BaseEntry {
                                    hash,
                                    size: remote_file.size,
                                    etag: remote_file.etag.clone(),
                                },
                            );
                        }
                        Err(error) => report.errors.push(error.to_string()),
                    }
                }
            }
            (None, None) => unreachable!("key came from one of the maps"),
        }
    }
    // Records for paths that errored keep their old base so the
    // next run still knows what changed.
    for (key, base) in &state.files {
        new_state
            .files
            .entry(key.clone())
            .or_insert_with(|| base.clone());
    }
    new_state.save(state_file)?;
    Ok(report)
}

/// Conflict resolution that loses nothing. Upload / two-way:
/// the remote version lands beside the local one as a conflict
/// copy and the local version is uploaded over the original
/// path. Download: the local version is renamed to the conflict
/// copy and the remote version takes the original path. Either
/// way the conflict copy is uploaded too, so both sides end
/// with both copies and the mode's winner at the original path.
#[allow(clippy::too_many_arguments)]
fn keep_both(
    client: &Client,
    vault: &Path,
    key: &str,
    local_file: &LocalFile,
    mode: SyncMode,
    stamp: &str,
    taken: &mut BTreeSet<String>,
    local: &mut BTreeMap<String, LocalFile>,
) -> Result<((String, BaseEntry), BaseEntry), SyncError> {
    let conflict = conflict_key(key, stamp, taken);
    taken.insert(conflict.clone());
    let conflict_dest = local_path(vault, &conflict);
    if mode == SyncMode::Download {
        if let Some(parent) = conflict_dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| SyncError::Local(e.to_string()))?;
        }
        std::fs::rename(local_path(vault, key), &conflict_dest)
            .map_err(|e| SyncError::Local(e.to_string()))?;
        let hash = client.download(key, &local_path(vault, key))?;
        let size = std::fs::metadata(local_path(vault, key))
            .map(|m| m.len())
            .unwrap_or(0);
        let conflict_etag = client.upload(vault, &conflict)?;
        local.insert(
            conflict.clone(),
            LocalFile {
                size: local_file.size,
                hash: local_file.hash.clone(),
            },
        );
        return Ok((
            (
                conflict,
                BaseEntry {
                    hash: local_file.hash.clone(),
                    size: local_file.size,
                    etag: conflict_etag,
                },
            ),
            BaseEntry {
                hash,
                size,
                etag: None,
            },
        ));
    }
    let conflict_hash = client.download(key, &conflict_dest)?;
    let conflict_size = std::fs::metadata(&conflict_dest)
        .map(|m| m.len())
        .unwrap_or(0);
    let etag = client.upload(vault, key)?;
    let conflict_etag = client.upload(vault, &conflict)?;
    local.insert(
        conflict.clone(),
        LocalFile {
            size: conflict_size,
            hash: conflict_hash.clone(),
        },
    );
    Ok((
        (
            conflict,
            BaseEntry {
                hash: conflict_hash,
                size: conflict_size,
                etag: conflict_etag,
            },
        ),
        BaseEntry {
            hash: local_file.hash.clone(),
            size: local_file.size,
            etag,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::sync::{Arc, Mutex};

    #[test]
    fn base64_and_url_encoding() {
        assert_eq!(base64(b"user:pass"), "dXNlcjpwYXNz");
        assert_eq!(base64(b"a"), "YQ==");
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(
            encode_key("笔记/我的 文件.md"),
            "%E7%AC%94%E8%AE%B0/%E6%88%91%E7%9A%84%20%E6%96%87%E4%BB%B6.md"
        );
        assert_eq!(decode_path("%E7%AC%94%E8%AE%B0/a+b.md"), "笔记/a+b.md");
    }

    #[test]
    fn config_validation() {
        let mut config = WebDavConfig {
            server: "dav.example.com/files".into(),
            username: "me".into(),
            password: "secret".into(),
        };
        assert!(config.base_url().is_err());
        config.server = "https://dav.example.com/files/".into();
        assert_eq!(config.base_url().unwrap(), "https://dav.example.com/files");
        assert!(!config.is_plain_http());
        config.server = "http://192.168.1.2:5005/eirvan".into();
        assert!(config.is_plain_http());
        config.password.clear();
        assert!(config.base_url().is_err());
    }

    #[test]
    fn multistatus_parsing_nextcloud_style() {
        let xml = br#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:"><d:response><d:href>/remote.php/dav/files/me/eirvan/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop></d:propstat></d:response>
<d:response><d:href>/remote.php/dav/files/me/eirvan/%E7%AC%94%E8%AE%B0.md</d:href><d:propstat><d:prop><d:resourcetype/><d:getcontentlength>12</d:getcontentlength><d:getetag>"abc123"</d:getetag></d:prop></d:propstat></d:response>
<d:response><d:href>https://dav.example.com/remote.php/dav/files/me/eirvan/sub/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop></d:propstat></d:response>
</d:multistatus>"#;
        let (files, dirs) = parse_multistatus(xml, "/remote.php/dav/files/me/eirvan", "");
        assert_eq!(files.len(), 1);
        assert_eq!(files["笔记.md"].size, 12);
        assert_eq!(files["笔记.md"].etag.as_deref(), Some("\"abc123\""));
        assert!(dirs.contains("sub"));
    }

    #[test]
    fn conflict_names_keep_extension_and_uniquify() {
        let mut taken = BTreeSet::new();
        taken.insert("a/笔记 (冲突-20261231-120000).md".to_owned());
        assert_eq!(
            conflict_key("a/笔记.md", "20261231-120000", &taken),
            "a/笔记 (冲突-20261231-120000-2).md"
        );
        assert_eq!(
            conflict_key("README", "20261231-120000", &BTreeSet::new()),
            "README (冲突-20261231-120000)"
        );
    }

    /// Minimal in-memory WebDAV server: PROPFIND/PUT/GET/MKCOL
    /// over a shared map, one request per connection.
    struct FakeDav {
        files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
        base: String,
    }

    fn fake_dav() -> FakeDav {
        let files: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
        let dirs: Arc<Mutex<BTreeSet<String>>> = Arc::default();
        dirs.lock().unwrap().insert(String::new());
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (server_files, server_dirs) = (files.clone(), dirs.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { break };
                handle(stream, &server_files, &server_dirs);
            }
        });
        FakeDav {
            files,
            base: format!("http://127.0.0.1:{port}/dav"),
        }
    }

    fn handle(
        stream: std::net::TcpStream,
        files: &Arc<Mutex<HashMap<String, Vec<u8>>>>,
        dirs: &Arc<Mutex<BTreeSet<String>>>,
    ) {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut line = String::new();
        if reader.read_line(&mut line).is_err() {
            return;
        }
        let mut parts = line.split_whitespace();
        let method = parts.next().unwrap_or("").to_owned();
        let raw_path = parts.next().unwrap_or("/").to_owned();
        let mut content_length = 0usize;
        let mut depth = String::new();
        loop {
            let mut header = String::new();
            if reader.read_line(&mut header).is_err() || header == "\r\n" {
                break;
            }
            let lower = header.to_ascii_lowercase();
            if let Some(value) = lower.strip_prefix("content-length:") {
                content_length = value.trim().parse().unwrap_or(0);
            }
            if let Some(value) = lower.strip_prefix("depth:") {
                depth = value.trim().to_owned();
            }
        }
        let mut body = vec![0u8; content_length];
        let _ = reader.read_exact(&mut body);
        let key = decode_path(raw_path.trim_start_matches("/dav").trim_matches('/'));
        let mut out = stream;
        let respond = |out: &mut std::net::TcpStream, status: u16, extra: &str, body: &[u8]| {
            let _ = write!(
                out,
                "HTTP/1.1 {status} X\r\ncontent-length: {}\r\nconnection: close\r\n{extra}\r\n",
                body.len()
            );
            let _ = out.write_all(body);
        };
        match method.as_str() {
            "MKCOL" => {
                let mut dirs = dirs.lock().unwrap();
                if dirs.contains(&key) {
                    respond(&mut out, 405, "", b"");
                } else {
                    dirs.insert(key);
                    respond(&mut out, 201, "", b"");
                }
            }
            "PUT" => {
                let etag = format!("\"{}\"", &blake3::hash(&body).to_hex()[..12]);
                files.lock().unwrap().insert(key, body);
                respond(&mut out, 201, &format!("etag: {etag}\r\n"), b"");
            }
            "GET" => match files.lock().unwrap().get(&key) {
                Some(bytes) => {
                    let bytes = bytes.clone();
                    respond(&mut out, 200, "", &bytes);
                }
                None => respond(&mut out, 404, "", b""),
            },
            "PROPFIND" => {
                let files = files.lock().unwrap();
                let dirs = dirs.lock().unwrap();
                if !dirs.contains(&key) && !files.contains_key(&key) {
                    respond(&mut out, 404, "", b"");
                    return;
                }
                let mut xml =
                    String::from("<?xml version=\"1.0\"?><d:multistatus xmlns:d=\"DAV:\">");
                let entry = |xml: &mut String,
                             href: &str,
                             is_dir: bool,
                             size: usize,
                             etag: &str| {
                    xml.push_str(&format!(
                        "<d:response><d:href>{href}</d:href><d:propstat><d:prop><d:resourcetype>{}</d:resourcetype><d:getcontentlength>{size}</d:getcontentlength><d:getetag>{etag}</d:getetag></d:prop></d:propstat></d:response>",
                        if is_dir { "<d:collection/>" } else { "" }
                    ));
                };
                let self_href = if key.is_empty() {
                    "/dav/".to_owned()
                } else {
                    format!("/dav/{}/", encode_key(&key))
                };
                entry(&mut xml, &self_href, true, 0, "");
                if depth != "0" {
                    let prefix = if key.is_empty() {
                        String::new()
                    } else {
                        format!("{key}/")
                    };
                    for dir in dirs.iter() {
                        if dir != &key
                            && dir.starts_with(&prefix)
                            && !dir[prefix.len()..].contains('/')
                        {
                            entry(&mut xml, &format!("/dav/{}/", encode_key(dir)), true, 0, "");
                        }
                    }
                    for (file_key, bytes) in files.iter() {
                        if file_key.starts_with(&prefix) && !file_key[prefix.len()..].contains('/')
                        {
                            let etag = format!("\"{}\"", &blake3::hash(bytes).to_hex()[..12]);
                            entry(
                                &mut xml,
                                &format!("/dav/{}", encode_key(file_key)),
                                false,
                                bytes.len(),
                                &etag,
                            );
                        }
                    }
                }
                xml.push_str("</d:multistatus>");
                respond(
                    &mut out,
                    207,
                    "content-type: application/xml\r\n",
                    xml.as_bytes(),
                );
            }
            _ => respond(&mut out, 405, "", b""),
        }
    }

    fn config(server: &FakeDav) -> WebDavConfig {
        WebDavConfig {
            server: server.base.clone(),
            username: "me".into(),
            password: "secret".into(),
        }
    }

    #[test]
    fn two_way_upload_download_and_conflict_keep_both() {
        let server = fake_dav();
        let vault = tempfile::tempdir().unwrap();
        let state_dir = tempfile::tempdir().unwrap();
        let state = state_dir.path().join("state.json");
        std::fs::write(vault.path().join("笔记.md"), "第一版").unwrap();
        std::fs::create_dir_all(vault.path().join("子目录")).unwrap();
        std::fs::write(vault.path().join("子目录/a.md"), "aaa").unwrap();
        // .eirvan metadata never syncs.
        std::fs::create_dir_all(vault.path().join(".eirvan")).unwrap();
        std::fs::write(vault.path().join(".eirvan/meta.json"), "{}").unwrap();

        let report = sync_vault(vault.path(), &config(&server), SyncMode::TwoWay, &state).unwrap();
        assert_eq!(report.uploaded, 2, "{report:?}");
        assert!(server.files.lock().unwrap().contains_key("笔记.md"));
        assert!(
            !server
                .files
                .lock()
                .unwrap()
                .keys()
                .any(|k| k.contains(".eirvan"))
        );

        // Second run: nothing changed.
        let report = sync_vault(vault.path(), &config(&server), SyncMode::TwoWay, &state).unwrap();
        assert_eq!(report.unchanged, 2, "{report:?}");

        // Remote-only change downloads.
        server
            .files
            .lock()
            .unwrap()
            .insert("子目录/a.md".into(), b"bbb-remote".to_vec());
        let report = sync_vault(vault.path(), &config(&server), SyncMode::TwoWay, &state).unwrap();
        assert_eq!(report.downloaded, 1, "{report:?}");
        assert_eq!(
            std::fs::read_to_string(vault.path().join("子目录/a.md")).unwrap(),
            "bbb-remote"
        );

        // Both sides change: conflict, both copies kept both sides.
        std::fs::write(vault.path().join("笔记.md"), "本地改的版本").unwrap();
        server
            .files
            .lock()
            .unwrap()
            .insert("笔记.md".into(), "远程改的版本".into());
        let report = sync_vault(vault.path(), &config(&server), SyncMode::TwoWay, &state).unwrap();
        assert_eq!(report.conflicts, vec!["笔记.md".to_owned()], "{report:?}");
        assert_eq!(
            std::fs::read_to_string(vault.path().join("笔记.md")).unwrap(),
            "本地改的版本"
        );
        let local_names: Vec<String> = std::fs::read_dir(vault.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        let conflict_name = local_names
            .iter()
            .find(|name| name.contains("冲突"))
            .expect("conflict copy exists locally");
        assert_eq!(
            std::fs::read_to_string(vault.path().join(conflict_name)).unwrap(),
            "远程改的版本"
        );
        assert!(
            server
                .files
                .lock()
                .unwrap()
                .keys()
                .any(|k| k.contains("冲突")),
            "conflict copy uploaded too"
        );

        // After the conflict the next run is clean.
        let report = sync_vault(vault.path(), &config(&server), SyncMode::TwoWay, &state).unwrap();
        assert!(report.conflicts.is_empty(), "{report:?}");
        assert_eq!(report.uploaded + report.downloaded, 0, "{report:?}");
    }

    #[test]
    fn download_mode_never_deletes_local_and_upload_never_deletes_remote() {
        let server = fake_dav();
        let vault = tempfile::tempdir().unwrap();
        let state_dir = tempfile::tempdir().unwrap();
        let state = state_dir.path().join("state.json");
        std::fs::write(vault.path().join("only-local.md"), "local").unwrap();
        server
            .files
            .lock()
            .unwrap()
            .insert("only-remote.md".into(), b"remote".to_vec());

        let report =
            sync_vault(vault.path(), &config(&server), SyncMode::Download, &state).unwrap();
        assert_eq!(report.downloaded, 1);
        assert!(vault.path().join("only-local.md").exists());

        let report = sync_vault(vault.path(), &config(&server), SyncMode::Upload, &state).unwrap();
        assert_eq!(report.uploaded, 1);
        assert!(server.files.lock().unwrap().contains_key("only-remote.md"));
    }

    #[test]
    fn first_sync_same_content_is_not_a_conflict() {
        let server = fake_dav();
        let vault = tempfile::tempdir().unwrap();
        let state_dir = tempfile::tempdir().unwrap();
        let state = state_dir.path().join("state.json");
        std::fs::write(vault.path().join("same.md"), "identical").unwrap();
        server
            .files
            .lock()
            .unwrap()
            .insert("same.md".into(), b"identical".to_vec());
        let report = sync_vault(vault.path(), &config(&server), SyncMode::TwoWay, &state).unwrap();
        assert!(report.conflicts.is_empty(), "{report:?}");
        assert_eq!(report.unchanged, 1);
    }
    #[test]
    fn proxy_server_forms() {
        assert_eq!(
            proxy_server_to_url("127.0.0.1:7890").as_deref(),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(
            proxy_server_to_url("http=127.0.0.1:7890;socks=127.0.0.1:7891").as_deref(),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(
            proxy_server_to_url("socks=127.0.0.1:7891").as_deref(),
            Some("socks5://127.0.0.1:7891")
        );
        assert_eq!(
            proxy_server_to_url("https=127.0.0.1:8443;http=127.0.0.1:7890").as_deref(),
            Some("http://127.0.0.1:8443")
        );
        assert_eq!(proxy_server_to_url("  "), None);
    }
}
