//! 时光机模块（手册 33.18.2）：适配层包住 Flowriter 已有的快照实现。
//!
//! 与原版的区别：以对象 ID 而不是文件路径作为历史的键，重命名和移动后历史仍在。

use std::path::PathBuf;

use eirvan_domain::ObjectId;
use flowriter_core::{HistOpts, History};
pub use flowriter_core::{HistoryItem, SaveResult};

pub struct TimeMachine {
    inner: History,
}

impl TimeMachine {
    /// `root`：应用数据目录，快照存于 `root/history/`。
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            inner: History::new(root),
        }
    }

    pub fn save(&self, id: ObjectId, content: &str) -> SaveResult {
        self.inner
            .save(&id.to_string(), content, &HistOpts::default())
    }

    pub fn milestone(&self, id: ObjectId, content: &str, tag: &str) -> bool {
        self.inner.milestone(&id.to_string(), content, tag)
    }

    pub fn list(&self, id: ObjectId) -> Vec<HistoryItem> {
        self.inner.list(&id.to_string())
    }

    pub fn read(&self, id: ObjectId, ts: u64) -> Option<String> {
        self.inner.read(&id.to_string(), ts as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_follows_object_id() {
        let d = tempfile::tempdir().unwrap();
        let tm = TimeMachine::new(d.path());
        let (a, b) = (ObjectId::new(), ObjectId::new());
        assert_eq!(tm.save(a, "第一版"), SaveResult::Saved);
        assert_eq!(tm.save(a, "第一版"), SaveResult::Unchanged);
        let ts = tm.list(a)[0].ts;
        assert_eq!(tm.read(a, ts).as_deref(), Some("第一版"));
        assert!(tm.list(b).is_empty());
    }
}
