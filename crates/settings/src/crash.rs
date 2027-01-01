//! Crash logging: a panic hook that records every crash to a local
//! log file, plus one-click export/send of the log bundle.
//!
//! The hook is installed once at startup ([`install_panic_hook`])
//! before any window exists. On panic it appends one file per crash
//! under `<user data>/logs/crash-<time>.log` with the panic
//! message, source location, thread, app version, device code and
//! a backtrace, then chains to the previous hook so stderr output
//! is unchanged. Old logs are pruned to the newest
//! [`MAX_LOG_FILES`]. Nothing is sent anywhere by the hook itself:
//! sending is a separate, explicit user action in settings
//! （一键发送走反馈上报接口，无服务器时暂存本机并明说）.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Once;

/// Keep at most this many crash logs; older ones are pruned.
pub const MAX_LOG_FILES: usize = 20;
/// One log file cap (backtraces are a few KB; this is generous).
pub const MAX_LOG_BYTES: u64 = 1024 * 1024;

static INSTALLED: Once = Once::new();

/// The crash-log folder inside the user data dir.
pub fn logs_dir(user_data_dir: &Path) -> PathBuf {
    user_data_dir.join("logs")
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// `YYYY-MM-DD HH:MM:SS UTC` from epoch milliseconds
/// (civil-from-days; no date crate in the workspace).
pub fn format_time_utc(ms: u64) -> String {
    let secs = (ms / 1000) as i64;
    let days = secs.div_euclid(86_400);
    let day_secs = secs.rem_euclid(86_400);
    let (hour, minute, second) = (day_secs / 3600, (day_secs % 3600) / 60, day_secs % 60);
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
    format!("{y:04}-{m:02}-{d:02} {hour:02}:{minute:02}:{second:02} UTC")
}

/// One crash record as log text. Pure so it is testable without
/// actually panicking the test process.
pub fn crash_record(
    version: &str,
    device_code: &str,
    thread: &str,
    message: &str,
    location: Option<&str>,
    backtrace: &str,
    at_ms: u64,
) -> String {
    format!(
        "EIRVAN crash log\n\
         time: {} ({at_ms})\n\
         version: {version}\n\
         device_code: {device_code}\n\
         os: {} {}\n\
         thread: {thread}\n\
         panic: {message}\n\
         location: {}\n\
         backtrace:\n{backtrace}\n",
        format_time_utc(at_ms),
        std::env::consts::OS,
        std::env::consts::ARCH,
        location.unwrap_or("unknown"),
    )
}

/// Writes one crash record file and prunes old ones. Returns the
/// file written. Best-effort: a crash handler must never panic.
pub fn write_crash_log(user_data_dir: &Path, record: &str) -> std::io::Result<PathBuf> {
    let dir = logs_dir(user_data_dir);
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("crash-{}.log", now_ms()));
    let mut file = std::fs::File::create(&path)?;
    file.write_all(record.as_bytes())?;
    prune_logs(&dir);
    Ok(path)
}

fn log_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.file_name()
                        .is_some_and(|name| name.to_string_lossy().starts_with("crash-"))
                        && path.extension().is_some_and(|ext| ext == "log")
                })
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files
}

fn prune_logs(dir: &Path) {
    let files = log_files(dir);
    if files.len() > MAX_LOG_FILES {
        for old in &files[..files.len() - MAX_LOG_FILES] {
            let _ = std::fs::remove_file(old);
        }
    }
}

/// How many crash logs are on disk.
pub fn crash_log_count(user_data_dir: &Path) -> usize {
    log_files(&logs_dir(user_data_dir)).len()
}

/// The newest crash log, if any.
pub fn latest_crash_log(user_data_dir: &Path) -> Option<PathBuf> {
    log_files(&logs_dir(user_data_dir)).pop()
}

/// Text of the newest crash log, tail-capped to `max_bytes` for
/// sending through the feedback/report channel.
pub fn latest_crash_text(user_data_dir: &Path, max_bytes: usize) -> Option<String> {
    let path = latest_crash_log(user_data_dir)?;
    let bytes = std::fs::read(path).ok()?;
    let start = bytes.len().saturating_sub(max_bytes);
    Some(String::from_utf8_lossy(&bytes[start..]).into_owned())
}

/// Installs the panic hook (once). `version`/`device_code` are
/// stamped into every record so a sent log identifies the build
/// and machine without the user typing anything.
pub fn install_panic_hook(user_data_dir: PathBuf, version: String, device_code: String) {
    INSTALLED.call_once(move || {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let message = if let Some(text) = info.payload().downcast_ref::<&str>() {
                (*text).to_owned()
            } else if let Some(text) = info.payload().downcast_ref::<String>() {
                text.clone()
            } else {
                "unknown panic payload".to_owned()
            };
            let location = info
                .location()
                .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()));
            let thread = std::thread::current()
                .name()
                .unwrap_or("unnamed")
                .to_owned();
            let backtrace = std::backtrace::Backtrace::force_capture().to_string();
            let record = crash_record(
                &version,
                &device_code,
                &thread,
                &message,
                location.as_deref(),
                &backtrace,
                now_ms(),
            );
            let _ = write_crash_log(&user_data_dir, &record);
            previous(info);
        }));
    });
}

/// Exports the crash-log bundle: `info.txt` (version/device/time)
/// plus every crash log, as one zip the user can attach anywhere.
/// Returns how many log files were packed.
pub fn export_crash_bundle(
    user_data_dir: &Path,
    dest: &Path,
    version: &str,
    device_code: &str,
) -> std::io::Result<usize> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let files = log_files(&logs_dir(user_data_dir));
    let tmp = dest.with_extension("zip.tmp");
    let result = (|| -> std::io::Result<usize> {
        let file = std::fs::File::create(&tmp)?;
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let info = format!(
            "EIRVAN crash log bundle\n\
             exported: {}\n\
             version: {version}\n\
             device_code: {device_code}\n\
             os: {} {}\n\
             crash_logs: {}\n",
            format_time_utc(now_ms()),
            std::env::consts::OS,
            std::env::consts::ARCH,
            files.len(),
        );
        zip.start_file("info.txt", options)
            .map_err(std::io::Error::other)?;
        zip.write_all(info.as_bytes())?;
        for path in &files {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "crash.log".to_owned());
            let bytes = std::fs::read(path).unwrap_or_default();
            let capped = &bytes[..bytes.len().min(MAX_LOG_BYTES as usize)];
            zip.start_file(format!("logs/{name}"), options)
                .map_err(std::io::Error::other)?;
            zip.write_all(capped)?;
        }
        zip.finish().map_err(std::io::Error::other)?;
        Ok(files.len())
    })();
    match result {
        Ok(count) => {
            std::fs::rename(&tmp, dest)?;
            Ok(count)
        }
        Err(error) => {
            let _ = std::fs::remove_file(&tmp);
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_and_time_format_are_readable() {
        assert_eq!(format_time_utc(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(
            format_time_utc(1_767_225_600_000),
            "2026-01-01 00:00:00 UTC"
        );
        let record = crash_record(
            "0.1.0",
            "E-TEST",
            "main",
            "boom",
            Some("src/main.rs:1:1"),
            "frame",
            0,
        );
        assert!(record.contains("version: 0.1.0"));
        assert!(record.contains("device_code: E-TEST"));
        assert!(record.contains("panic: boom"));
    }

    #[test]
    fn write_latest_prune_and_bundle() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(crash_log_count(dir.path()), 0);
        assert!(latest_crash_log(dir.path()).is_none());
        for index in 0..MAX_LOG_FILES + 3 {
            // Distinct ms names come from the clock; write files
            // directly to control ordering in the test.
            let logs = logs_dir(dir.path());
            std::fs::create_dir_all(&logs).unwrap();
            std::fs::write(
                logs.join(format!("crash-{:020}.log", index)),
                format!("crash {index}"),
            )
            .unwrap();
        }
        prune_logs(&logs_dir(dir.path()));
        assert_eq!(crash_log_count(dir.path()), MAX_LOG_FILES);
        let latest = latest_crash_text(dir.path(), 1024).unwrap();
        assert!(latest.contains(&format!("crash {}", MAX_LOG_FILES + 2)));

        let bundle = dir.path().join("bundle.zip");
        let packed = export_crash_bundle(dir.path(), &bundle, "0.1.0", "E-TEST").unwrap();
        assert_eq!(packed, MAX_LOG_FILES);
        let archive = zip::ZipArchive::new(std::fs::File::open(&bundle).unwrap()).unwrap();
        assert_eq!(archive.len(), MAX_LOG_FILES + 1);
    }
}
