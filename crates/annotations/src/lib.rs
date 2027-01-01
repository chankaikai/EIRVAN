//! Highlights and comments. They are anchored to a block id plus the quoted
//! text, never to a global offset, so edits elsewhere do not move them.

use eirvan_document::{Block, BlockId};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Kind {
    Highlight { color: String },
    Comment { body: String },
    Bookmark { label: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Annotation {
    pub id: Uuid,
    pub block: BlockId,
    /// Marked text. Empty means the whole block.
    pub quote: String,
    pub kind: Kind,
    pub created_at_ms: u64,
}

impl Annotation {
    pub fn new(block: BlockId, quote: impl Into<String>, kind: Kind, now_ms: u64) -> Self {
        Self {
            id: Uuid::new_v4(),
            block,
            quote: quote.into(),
            kind,
            created_at_ms: now_ms,
        }
    }

    /// Byte range within the block text, or `None` if the anchor is lost.
    /// Lost annotations are kept: the text may come back through a restore.
    pub fn locate(&self, blocks: &[Block]) -> Option<std::ops::Range<usize>> {
        let block = blocks.iter().find(|b| b.id == self.block)?;
        if self.quote.is_empty() {
            return Some(0..block.text.len());
        }
        block
            .text
            .find(&self.quote)
            .map(|start| start..start + self.quote.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eirvan_document::reconcile;

    #[test]
    fn follows_its_paragraph() {
        let old = reconcile(&[], "开头\n\n需要批注的句子\n");
        let note = Annotation::new(old[1].id, "批注", Kind::Comment { body: "改".into() }, 0);
        let new = reconcile(&old, "新段落\n\n开头\n\n这是需要批注的句子\n");
        assert!(note.locate(&new).is_some());
    }
}
