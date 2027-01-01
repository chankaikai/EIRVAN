//! Time machine. Each version lists block ids and content hashes; block text
//! is stored once per distinct content.

use std::collections::BTreeMap;

use eirvan_document::{Block, BlockId};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockRef {
    pub id: BlockId,
    pub hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    pub id: Uuid,
    pub created_at_ms: u64,
    pub label: String,
    pub blocks: Vec<BlockRef>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct History {
    /// Oldest first.
    pub versions: Vec<Version>,
    /// Content hash to block text.
    pub objects: BTreeMap<String, std::sync::Arc<str>>,
}

/// One distinct state of a paragraph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revision<'a> {
    pub version: Uuid,
    pub created_at_ms: u64,
    pub text: &'a str,
}

pub fn content_hash(text: &str) -> String {
    blake3::hash(text.as_bytes()).to_hex().to_string()
}

impl History {
    /// Records the blocks as a new version. Returns `None` when nothing
    /// changed since the latest version.
    pub fn commit(&mut self, blocks: &[Block], label: &str, now_ms: u64) -> Option<Uuid> {
        let refs: Vec<BlockRef> = blocks
            .iter()
            .map(|b| BlockRef {
                id: b.id,
                hash: content_hash(&b.text),
            })
            .collect();
        if self.versions.last().is_some_and(|v| v.blocks == refs) {
            return None;
        }
        for (block, r) in blocks.iter().zip(&refs) {
            self.objects
                .entry(r.hash.clone())
                .or_insert_with(|| block.text.clone());
        }
        let id = Uuid::new_v4();
        self.versions.push(Version {
            id,
            created_at_ms: now_ms,
            label: label.to_owned(),
            blocks: refs,
        });
        Some(id)
    }

    /// Full block list of a version.
    pub fn blocks_of(&self, version: Uuid) -> Option<Vec<Block>> {
        let version = self.versions.iter().find(|v| v.id == version)?;
        version
            .blocks
            .iter()
            .map(|r| {
                Some(Block {
                    id: r.id,
                    text: self.objects.get(&r.hash)?.clone(),
                })
            })
            .collect()
    }

    /// Every distinct state one paragraph has had, oldest first.
    pub fn block_revisions(&self, block: BlockId) -> Vec<Revision<'_>> {
        let mut last = None;
        let mut out = Vec::new();
        for version in &self.versions {
            let Some(r) = version.blocks.iter().find(|r| r.id == block) else {
                continue;
            };
            if last != Some(&r.hash)
                && let Some(text) = self.objects.get(&r.hash)
            {
                out.push(Revision {
                    version: version.id,
                    created_at_ms: version.created_at_ms,
                    text,
                });
                last = Some(&r.hash);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eirvan_document::reconcile;

    #[test]
    fn versions_and_paragraph_revisions() {
        let mut history = History::default();
        let v1 = reconcile(&[], "不变的段落\n\n会被修改的段落内容\n");
        let first = history.commit(&v1, "一", 1).unwrap();
        assert!(history.commit(&v1, "重复", 2).is_none());
        let v2 = reconcile(&v1, "不变的段落\n\n会被修改的段落内容！\n");
        history.commit(&v2, "二", 3).unwrap();

        assert_eq!(history.blocks_of(first).unwrap(), v1);
        assert_eq!(history.objects.len(), 3);
        assert_eq!(history.block_revisions(v1[1].id).len(), 2);
        assert_eq!(history.block_revisions(v1[0].id).len(), 1);
    }
}
