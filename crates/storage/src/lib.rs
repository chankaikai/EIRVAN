//! 存储层：原子写入（手册 8.12.3）。
//!
//! 在目标同一目录写临时文件，刷盘后用系统的原子替换提交。
//! 任何一步失败都返回错误，原文件保持不变。

use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("写入 {path} 失败：{source}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

pub fn atomic_write(path: &Path, data: &[u8]) -> Result<(), StorageError> {
    let fail = |source| StorageError::Write {
        path: path.to_owned(),
        source,
    };
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(fail)?;
    tmp.write_all(data).map_err(fail)?;
    // 保留原文件权限，避免临时文件的默认权限覆盖用户设置
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.permissions().readonly() {
            return Err(fail(std::io::ErrorKind::PermissionDenied.into()));
        }
        tmp.as_file()
            .set_permissions(meta.permissions())
            .map_err(fail)?;
    }
    tmp.as_file().sync_all().map_err(fail)?;
    tmp.persist(path).map_err(|e| fail(e.error))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_and_replaces_without_leftovers() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("笔记.md");
        atomic_write(&f, "一".as_bytes()).unwrap();
        atomic_write(&f, "二".as_bytes()).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "二");
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1);
    }

    #[test]
    fn read_only_target_is_not_overwritten() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("a.md");
        std::fs::write(&f, "old").unwrap();
        let mut p = std::fs::metadata(&f).unwrap().permissions();
        p.set_readonly(true);
        std::fs::set_permissions(&f, p).unwrap();
        assert!(atomic_write(&f, b"new").is_err());
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "old");
    }

    #[test]
    fn missing_directory_is_an_error() {
        let d = tempfile::tempdir().unwrap();
        assert!(atomic_write(&d.path().join("no/a.md"), b"x").is_err());
    }
}
