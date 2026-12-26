//! 领域层：对象身份与类型（手册第 5.3 节）。不依赖任何 UI 框架或数据库驱动。

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// 对象永久身份（UUIDv7）。重命名、移动都不改变它。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ObjectId(Uuid);

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("无效的对象 ID：{0}")]
pub struct InvalidObjectId(String);

impl ObjectId {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self(Uuid::now_v7())
    }
}

impl std::str::FromStr for ObjectId {
    type Err = InvalidObjectId;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Uuid::parse_str(s)
            .map(Self)
            .map_err(|_| InvalidObjectId(s.to_owned()))
    }
}

impl std::fmt::Display for ObjectId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// 对象类型注册表（手册 5.3.4）。新类型在这里登记。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ObjectType {
    #[serde(rename = "document.markdown")]
    DocumentMarkdown,
    #[serde(rename = "document.native")]
    DocumentNative,
    #[serde(rename = "note")]
    Note,
    #[serde(rename = "asset.image")]
    AssetImage,
    #[serde(rename = "asset.audio")]
    AssetAudio,
    #[serde(rename = "asset.video")]
    AssetVideo,
    #[serde(rename = "asset.attachment")]
    AssetAttachment,
    #[serde(rename = "music.score")]
    MusicScore,
    #[serde(rename = "workbook")]
    Workbook,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_round_trips_and_is_unique() {
        let id = ObjectId::new();
        assert_eq!(id.to_string().parse::<ObjectId>(), Ok(id));
        assert_ne!(id, ObjectId::new());
        assert!("../etc".parse::<ObjectId>().is_err());
    }

    #[test]
    fn type_ids_match_handbook() {
        let s = serde_json::to_string(&ObjectType::DocumentMarkdown).unwrap();
        assert_eq!(s, "\"document.markdown\"");
    }
}
