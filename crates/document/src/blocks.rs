//! A block is a top-level Markdown element plus the blank lines after it.
//! Concatenating all blocks reproduces the source exactly.

use pulldown_cmark::{Event, Options, Parser};
use serde::{Deserialize, Serialize};
use similar::TextDiff;
use uuid::Uuid;

/// Identity of a paragraph. It survives edits and moves, so history and
/// annotations can follow the paragraph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BlockId(pub Uuid);

impl BlockId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for BlockId {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub id: BlockId,
    /// Shared so incremental reconcile / preview snapshots clone blocks
    /// without copying paragraph text.
    pub text: std::sync::Arc<str>,
}

/// Splits Markdown into source slices, one per top-level element.
pub fn split(source: &str) -> Vec<&str> {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS
        | Options::ENABLE_MATH;
    let mut starts = Vec::new();
    let mut depth = 0usize;
    for (event, range) in Parser::new_ext(source, options).into_offset_iter() {
        match event {
            Event::Start(_) => {
                if depth == 0 {
                    starts.push(range.start);
                }
                depth += 1;
            }
            Event::End(_) => depth -= 1,
            _ if depth == 0 => starts.push(range.start),
            _ => {}
        }
    }
    if source.is_empty() {
        return Vec::new();
    }
    // Cut at line starts so indentation stays with its block. Text the parser
    // does not report (such as link definitions) joins the previous block.
    let mut cuts = vec![0];
    for start in starts {
        let line = source[..start].rfind('\n').map_or(0, |i| i + 1);
        if line > *cuts.last().unwrap_or(&0) {
            cuts.push(line);
        }
    }
    cuts.push(source.len());
    cuts.windows(2).map(|w| &source[w[0]..w[1]]).collect()
}

/// Minimum similarity for an edited paragraph to keep its identity.
const SAME_PARAGRAPH: f32 = 0.4;

/// Splits `source` and carries identifiers over from `previous`: first by
/// identical content, then by similarity. Anything left gets a new id.
///
/// Incremental: the unchanged prefix/suffix of blocks is matched against
/// `source` by exact text and only the changed middle (plus one neighbour
/// block on each side, so merges/splits at the boundary re-segment
/// correctly) is re-split. A one-character keystroke in a 10k-block
/// document therefore re-parses a handful of blocks, not the document.
pub fn reconcile(previous: &[Block], source: &str) -> Vec<Block> {
    if previous.is_empty() {
        return split(source)
            .into_iter()
            .map(|text| Block {
                id: BlockId::new(),
                text: std::sync::Arc::from(text),
            })
            .collect();
    }
    // Longest prefix of previous blocks appearing verbatim at the start.
    let mut prefix = 0usize;
    let mut offset = 0usize;
    while prefix < previous.len() {
        let text = &previous[prefix].text;
        if source[offset..].starts_with(&**text) {
            offset += text.len();
            prefix += 1;
        } else {
            break;
        }
    }
    // Longest suffix of previous blocks appearing verbatim at the end,
    // not overlapping the prefix.
    let mut suffix = 0usize;
    let mut tail = source.len();
    while suffix < previous.len() - prefix {
        let text = &previous[previous.len() - 1 - suffix].text;
        if tail >= offset + text.len() && source[..tail].ends_with(&**text) {
            tail -= text.len();
            suffix += 1;
        } else {
            break;
        }
    }
    // Re-segment the middle plus one neighbour each side: deleting the
    // blank line between two paragraphs merges them, and that merge must
    // be seen by the splitter.
    let lo = prefix.saturating_sub(1);
    let hi = (previous.len() - suffix + 1).min(previous.len());
    let region_start: usize = previous[..lo].iter().map(|b| b.text.len()).sum();
    let region_end = source.len() - previous[hi..].iter().map(|b| b.text.len()).sum::<usize>();
    if region_start > region_end || region_end > source.len() {
        // Defensive: inconsistent offsets fall back to a full reconcile.
        return reconcile_full(previous, source);
    }
    let middle = reconcile_full(&previous[lo..hi], &source[region_start..region_end]);
    let mut out = Vec::with_capacity(lo + middle.len() + (previous.len() - hi));
    out.extend(previous[..lo].iter().cloned());
    out.extend(middle);
    out.extend(previous[hi..].iter().cloned());
    debug_assert_eq!(
        out.iter().map(|b| &*b.text).collect::<String>(),
        source,
        "incremental reconcile must stay lossless"
    );
    out
}

/// Full-document reconcile; also used for the changed middle region.
/// Similarity matching is capped: with many unmatched blocks on both
/// sides (wholesale rewrite), pair positionally instead of running an
/// O(n^2) char-diff over every candidate pair.
fn reconcile_full(previous: &[Block], source: &str) -> Vec<Block> {
    let parts = split(source);
    let mut ids: Vec<Option<BlockId>> = vec![None; parts.len()];
    let mut used = vec![false; previous.len()];

    let mut exact: std::collections::HashMap<&str, std::collections::VecDeque<usize>> =
        Default::default();
    for (i, block) in previous.iter().enumerate() {
        exact.entry(block.text.trim_end()).or_default().push_back(i);
    }
    for (slot, part) in ids.iter_mut().zip(&parts) {
        if let Some(i) = exact.get_mut(part.trim_end()).and_then(|q| q.pop_front()) {
            *slot = Some(previous[i].id);
            used[i] = true;
        }
    }

    let unmatched_new: Vec<usize> = ids
        .iter()
        .enumerate()
        .filter(|(_, id)| id.is_none())
        .map(|(i, _)| i)
        .collect();
    let unmatched_old: Vec<usize> = used
        .iter()
        .enumerate()
        .filter(|(_, u)| !**u)
        .map(|(i, _)| i)
        .collect();
    // Char-diff similarity is quadratic; only run it when the product of
    // unmatched counts is small (the normal typing case is 1x1).
    const SIMILARITY_BUDGET: usize = 4096;
    if unmatched_new.len() * unmatched_old.len() <= SIMILARITY_BUDGET {
        for &slot_index in &unmatched_new {
            let part = parts[slot_index];
            let best = unmatched_old
                .iter()
                .filter(|&&i| !used[i])
                .map(|&i| (i, TextDiff::from_chars(&*previous[i].text, part).ratio()))
                .max_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((i, ratio)) = best
                && ratio >= SAME_PARAGRAPH
            {
                ids[slot_index] = Some(previous[i].id);
                used[i] = true;
            }
        }
    } else {
        // Wholesale change: keep identity positionally where the text is
        // still recognisably the same paragraph (cheap length+prefix
        // heuristic instead of full char diff).
        for (&slot_index, &old_index) in unmatched_new.iter().zip(&unmatched_old) {
            let (old, new) = (previous[old_index].text.trim(), parts[slot_index].trim());
            let common = old
                .chars()
                .zip(new.chars())
                .take_while(|(a, b)| a == b)
                .count();
            let longest = old.chars().count().max(new.chars().count()).max(1);
            if common as f32 / longest as f32 >= SAME_PARAGRAPH {
                ids[slot_index] = Some(previous[old_index].id);
            }
        }
    }

    ids.into_iter()
        .zip(parts)
        .map(|(id, text)| Block {
            id: id.unwrap_or_default(),
            text: std::sync::Arc::from(text),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_is_lossless() {
        let source =
            "\n\n# 标题\n\n段落一\n续行\n\n- a\n- b\n\n```rs\nlet x = 1;\n\n```\n\n[r]: http://a\n";
        assert_eq!(split(source).concat(), source);
    }

    #[test]
    fn incremental_reconcile_keeps_ids_and_merges() {
        let mut source = String::new();
        for i in 0..200 {
            source.push_str(&format!("第 {i} 段正文内容\n\n"));
        }
        let before = reconcile(&[], &source);
        // One-character edit in the middle: every other id survives.
        let edited = source.replacen("第 100 段正文内容", "第 100 段正文内容改", 1);
        let after = reconcile(&before, &edited);
        assert_eq!(after.len(), before.len());
        for (a, b) in before.iter().zip(&after) {
            assert_eq!(a.id, b.id);
        }
        assert_eq!(after.iter().map(|b| &*b.text).collect::<String>(), edited);
        // Deleting the blank line between two paragraphs merges them;
        // the merged block keeps one of the two ids, neighbours keep theirs.
        let merged = source.replacen(
            "第 50 段正文内容\n\n第 51 段",
            "第 50 段正文内容\n第 51 段",
            1,
        );
        let after = reconcile(&before, &merged);
        assert_eq!(after.iter().map(|b| &*b.text).collect::<String>(), merged);
        assert_eq!(after[49].id, before[49].id);
        assert!(after[50].id == before[50].id || after[50].id == before[51].id);
        assert_eq!(after[51].id, before[52].id);
        // Splitting a paragraph with a blank line.
        let split_src = source.replacen("第 60 段正文内容", "第 60 段\n\n正文内容", 1);
        let after = reconcile(&before, &split_src);
        assert_eq!(
            after.iter().map(|b| &*b.text).collect::<String>(),
            split_src
        );
        assert_eq!(after[59].id, before[59].id);
        assert_eq!(after[62].id, before[61].id);
    }

    #[test]
    fn ids_follow_edits_and_moves() {
        let a = reconcile(&[], "第一段内容在这里\n\n第二段完全不同的文字\n");
        let b = reconcile(&a, "第二段完全不同的文字\n\n第一段内容在这里（已修改）\n");
        assert_eq!(b[0].id, a[1].id);
        assert_eq!(b[1].id, a[0].id);
    }
}
