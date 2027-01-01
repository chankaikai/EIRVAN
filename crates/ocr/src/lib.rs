//! Image OCR (图片识别文字): local engine interface + optional
//! engine packs, with an honest no-engine fallback.
//!
//! Why there is no built-in engine in this build, stated plainly:
//! - Windows.Media.Ocr is a WinRT API; calling it needs `unsafe`
//!   FFI, and this workspace forbids `unsafe` outright.
//! - Pure-Rust OCR (e.g. ocrs + rten) needs detection/recognition
//!   model files of several MB plus a runtime; bundling that into
//!   every install for an occasional feature is the wrong trade,
//!   and the models are exactly what an optional pack is for.
//! - Tesseract bindings wrap a native C library (also `unsafe`).
//!
//! So OCR runs through a *local engine the user points at*:
//! 1. An external command template in settings, e.g.
//!    `C:\Program Files\Tesseract-OCR\tesseract.exe {image} stdout -l chi_sim+eng`
//!    — any locally installed OCR tool whose stdout is the text.
//! 2. Optional engine packs: folders under the user-data
//!    `ocr-packs/` directory with an `ocr-pack.json` manifest
//!    (schema below). A pack is only *discovered and described*
//!    automatically; its command is copied into settings only
//!    when the user explicitly presses “启用” for that pack, so
//!    dropping files on disk never silently runs third-party
//!    code (same boundary as declarative plugins). A future
//!    bundled pure-Rust engine ships as such a pack (models +
//!    a small runner) without changing this interface.
//!
//! With no engine configured the UI says so and offers manual
//! paste: type or paste the text yourself and insert it the same
//! way. Nothing is ever sent to a cloud OCR service.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use eirvan_i18n::{t, tf};
use serde::Deserialize;

/// Recognised-text cap; OCR output beyond this is truncated with
/// an error rather than flooding the document.
pub const MAX_TEXT_BYTES: usize = 1024 * 1024;
/// One recognition run's time budget.
pub const RUN_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug)]
pub enum OcrError {
    /// No engine configured / pack invalid: message is user-facing.
    Unavailable(String),
    /// The engine ran and failed (or timed out).
    Failed(String),
}

impl std::fmt::Display for OcrError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(message) | Self::Failed(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for OcrError {}

/// A local OCR engine. Implementations must be offline: image in,
/// text out, no network.
pub trait OcrEngine {
    fn name(&self) -> String;
    fn recognize(&self, image: &Path) -> Result<String, OcrError>;
}

/// The placeholder every command template must contain.
pub const IMAGE_PLACEHOLDER: &str = "{image}";

/// Splits a command template into argv, honouring double quotes
/// (Windows paths with spaces). No shell is involved, ever:
/// the program is executed directly with these arguments.
pub fn split_template(template: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut has_token = false;
    for ch in template.chars() {
        match ch {
            '"' => {
                quoted = !quoted;
                has_token = true;
            }
            c if c.is_whitespace() && !quoted => {
                if has_token {
                    args.push(std::mem::take(&mut current));
                    has_token = false;
                }
            }
            c => {
                current.push(c);
                has_token = true;
            }
        }
    }
    if has_token {
        args.push(current);
    }
    args
}

/// Validates a command template before it is stored or run.
pub fn validate_template(template: &str) -> Result<Vec<String>, OcrError> {
    let args = split_template(template.trim());
    if args.is_empty() {
        return Err(OcrError::Unavailable(
            t("OCR 命令还没填：填本地 OCR 程序的路径，图片位置写 {image}").to_owned(),
        ));
    }
    if !args.iter().any(|arg| arg.contains(IMAGE_PLACEHOLDER)) {
        return Err(OcrError::Unavailable(
            t("OCR 命令里要有 {image} 占位符，识别时它会被换成图片路径").to_owned(),
        ));
    }
    Ok(args)
}

/// Engine backed by a user-configured local command whose stdout
/// is the recognised text (Tesseract's `stdout` mode fits).
pub struct ExternalCommandEngine {
    pub template: String,
}

impl OcrEngine for ExternalCommandEngine {
    fn name(&self) -> String {
        split_template(&self.template)
            .first()
            .and_then(|program| {
                Path::new(program)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| t("本地 OCR 命令").to_owned())
    }

    fn recognize(&self, image: &Path) -> Result<String, OcrError> {
        let args = validate_template(&self.template)?;
        let image_arg = image.to_string_lossy().into_owned();
        let argv: Vec<String> = args
            .iter()
            .map(|arg| arg.replace(IMAGE_PLACEHOLDER, &image_arg))
            .collect();
        let mut command = Command::new(&argv[0]);
        command.args(&argv[1..]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            // CREATE_NO_WINDOW: OCR engines are console tools;
            // never flash a console over the editor.
            command.creation_flags(0x0800_0000);
        }
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| {
                OcrError::Failed(tf(
                    "启动 OCR 程序失败：{error}（检查设置里的命令路径）",
                    &[("error", error.to_string())],
                ))
            })?;
        // Drain stdout on a thread so a chatty engine cannot
        // deadlock against a full pipe while we poll for exit.
        let mut stdout = child.stdout.take().expect("stdout piped");
        let reader = std::thread::spawn(move || {
            use std::io::Read as _;
            let mut bytes = Vec::new();
            let _ = stdout
                .by_ref()
                .take((MAX_TEXT_BYTES + 1) as u64)
                .read_to_end(&mut bytes);
            bytes
        });
        let deadline = Instant::now() + RUN_TIMEOUT;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Ok(None) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(OcrError::Failed(
                        t("OCR 识别超时（超过 120 秒），已停止该程序").to_owned(),
                    ));
                }
                Err(error) => {
                    return Err(OcrError::Failed(tf(
                        "OCR 程序运行失败：{error}",
                        &[("error", error.to_string())],
                    )));
                }
            }
        };
        let bytes = reader.join().unwrap_or_default();
        if bytes.len() > MAX_TEXT_BYTES {
            return Err(OcrError::Failed(
                t("OCR 识别出的文字超过 1 MiB，已中止插入").to_owned(),
            ));
        }
        if !status.success() {
            let mut stderr = String::new();
            if let Some(mut pipe) = child.stderr.take() {
                use std::io::Read as _;
                let _ = pipe.by_ref().take(4096).read_to_string(&mut stderr);
            }
            let detail = stderr.trim();
            return Err(OcrError::Failed(if detail.is_empty() {
                tf(
                    "OCR 程序退出码 {code}，没有识别结果",
                    &[("code", status.code().unwrap_or(-1).to_string())],
                )
            } else {
                tf("OCR 程序报错：{detail}", &[("detail", detail.to_owned())])
            }));
        }
        let text = String::from_utf8_lossy(&bytes).trim().to_owned();
        if text.is_empty() {
            return Err(OcrError::Failed(
                t("OCR 没有识别出文字（图片里可能没有清晰文字，或语言包不对）").to_owned(),
            ));
        }
        Ok(text)
    }
}

/// Sniffs an image by magic bytes; returns its extension.
/// Used to reject non-images before handing them to an engine.
pub fn image_extension(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        Some("png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("jpg")
    } else if bytes.starts_with(b"GIF8") {
        Some("gif")
    } else if bytes.starts_with(b"BM") {
        Some("bmp")
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else if bytes.starts_with(&[0x49, 0x49, 0x2a, 0x00])
        || bytes.starts_with(&[0x4d, 0x4d, 0x00, 0x2a])
    {
        Some("tif")
    } else {
        None
    }
}

// ---- Optional engine packs ----

/// `ocr-pack.json` manifest (schema 1). `command` is a template
/// whose program path is relative to the pack folder, e.g.
/// `tesseract/tesseract.exe {image} stdout -l chi_sim+eng`.
#[derive(Clone, Debug, Deserialize)]
struct PackManifest {
    schema: u32,
    id: String,
    name: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    command: String,
}

/// A discovered, validated engine pack. Discovery never runs it;
/// `command_template` is what “启用” copies into settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnginePack {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub dir: PathBuf,
    /// Absolute-program command template ready for settings.
    pub command_template: String,
}

/// Where packs live inside the user-data folder.
pub fn packs_dir(user_data_dir: &Path) -> PathBuf {
    user_data_dir.join("ocr-packs")
}

fn valid_pack_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Scans `dir`'s subfolders for `ocr-pack.json` manifests.
/// Invalid packs are reported in the second return value (name +
/// reason) instead of being silently dropped or crashing.
pub fn discover_packs(dir: &Path) -> (Vec<EnginePack>, Vec<String>) {
    let mut packs = Vec::new();
    let mut problems = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (packs, problems);
    };
    let mut subdirs: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir() && !path.is_symlink())
        .collect();
    subdirs.sort();
    for subdir in subdirs {
        let manifest_path = subdir.join("ocr-pack.json");
        if !manifest_path.is_file() {
            continue;
        }
        match load_pack(&subdir, &manifest_path) {
            Ok(pack) => packs.push(pack),
            Err(reason) => problems.push(format!(
                "{}：{reason}",
                subdir
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default()
            )),
        }
    }
    (packs, problems)
}

fn load_pack(dir: &Path, manifest_path: &Path) -> Result<EnginePack, String> {
    let bytes = std::fs::read(manifest_path).map_err(|e| e.to_string())?;
    if bytes.len() > 64 * 1024 {
        return Err(t("资源包清单过大").to_owned());
    }
    let manifest: PackManifest =
        serde_json::from_slice(&bytes).map_err(|_| t("资源包清单不是有效的 JSON").to_owned())?;
    if manifest.schema != 1 {
        return Err(tf(
            "不支持的资源包清单版本 {schema}",
            &[("schema", manifest.schema.to_string())],
        ));
    }
    if !valid_pack_id(&manifest.id) || manifest.name.trim().is_empty() {
        return Err(t("资源包 id 或名称不正确").to_owned());
    }
    if !manifest.kind.is_empty() && manifest.kind != "external_command" {
        return Err(tf(
            "本版还不支持这种资源包类型：{kind}",
            &[("kind", manifest.kind.clone())],
        ));
    }
    let args = validate_template(&manifest.command).map_err(|e| e.to_string())?;
    // The program must live inside the pack folder: a pack may
    // not point at arbitrary programs elsewhere on disk.
    let program = Path::new(&args[0]);
    if program.is_absolute()
        || program
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return Err(t("资源包的程序路径必须在资源包文件夹内").to_owned());
    }
    let program_path = dir.join(program);
    if !program_path.is_file() {
        return Err(tf(
            "资源包里找不到程序 {program}",
            &[("program", args[0].clone())],
        ));
    }
    let mut template = format!("\"{}\"", program_path.display());
    for arg in &args[1..] {
        template.push(' ');
        if arg.contains(' ') {
            template.push_str(&format!("\"{arg}\""));
        } else {
            template.push_str(arg);
        }
    }
    Ok(EnginePack {
        id: manifest.id,
        name: manifest.name,
        version: manifest.version,
        description: manifest.description,
        dir: dir.to_owned(),
        command_template: template,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_splitting_honours_quotes() {
        assert_eq!(
            split_template(
                r#""C:\Program Files\Tesseract-OCR\tesseract.exe" {image} stdout -l chi_sim+eng"#
            ),
            vec![
                r"C:\Program Files\Tesseract-OCR\tesseract.exe",
                "{image}",
                "stdout",
                "-l",
                "chi_sim+eng"
            ]
        );
        assert!(validate_template("tesseract stdout").is_err());
        assert!(validate_template("").is_err());
        assert!(validate_template("tesseract {image} stdout").is_ok());
    }

    #[test]
    fn image_sniffing_by_magic() {
        assert_eq!(
            image_extension(&[0x89, b'P', b'N', b'G', 13, 10, 26, 10]),
            Some("png")
        );
        assert_eq!(image_extension(&[0xff, 0xd8, 0xff, 0xe0]), Some("jpg"));
        assert_eq!(image_extension(b"not an image"), None);
    }

    #[test]
    fn missing_program_is_a_plain_error() {
        let engine = ExternalCommandEngine {
            template: "eirvan-no-such-ocr-program {image} stdout".into(),
        };
        let error = engine.recognize(Path::new("x.png")).unwrap_err();
        assert!(error.to_string().contains("启动 OCR 程序失败"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn external_command_round_trip() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("fake-ocr.sh");
        std::fs::write(&script, "#!/bin/sh\necho \"识别结果 $1\"\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let engine = ExternalCommandEngine {
            template: format!("{} {{image}} stdout", script.display()),
        };
        let text = engine.recognize(Path::new("/tmp/pic.png")).unwrap();
        assert_eq!(text, "识别结果 /tmp/pic.png");
    }

    #[test]
    fn pack_discovery_validates_and_resolves() {
        let root = tempfile::tempdir().unwrap();
        let pack_dir = root.path().join("tesseract-pack");
        std::fs::create_dir_all(pack_dir.join("bin")).unwrap();
        std::fs::write(pack_dir.join("bin/tesseract.exe"), b"fake").unwrap();
        std::fs::write(
            pack_dir.join("ocr-pack.json"),
            r#"{"schema":1,"id":"tesseract-chi","name":"Tesseract 中文包","version":"5.3","description":"离线中文识别","kind":"external_command","command":"bin/tesseract.exe {image} stdout -l chi_sim+eng"}"#,
        )
        .unwrap();
        // A pack escaping its folder is rejected, with a reason.
        let bad_dir = root.path().join("bad-pack");
        std::fs::create_dir_all(&bad_dir).unwrap();
        std::fs::write(
            bad_dir.join("ocr-pack.json"),
            r#"{"schema":1,"id":"bad","name":"Bad","kind":"external_command","command":"../evil.exe {image}"}"#,
        )
        .unwrap();

        let (packs, problems) = discover_packs(root.path());
        assert_eq!(packs.len(), 1);
        assert_eq!(packs[0].id, "tesseract-chi");
        assert!(packs[0].command_template.contains("tesseract.exe"));
        assert!(packs[0].command_template.contains("{image}"));
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("bad-pack"), "{problems:?}");
    }
}
