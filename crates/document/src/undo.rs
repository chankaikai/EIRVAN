//! Per-document undo/redo stack (Word-style Ctrl+Z/Y).
//!
//! One stack per tab: editing tab A, then tab B, then returning
//! to A must still undo A's last change (the old single global
//! stack only looked at its top entry, so A's entry buried under
//! B's read as "nothing to undo"). Typing coalesces inside an
//! 800ms window; forced snapshots (format, table ops, paste)
//! always start a new step. Entries carry the caret so undo
//! lands where the user was, not at the document start.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UndoEntry {
    pub text: String,
    pub caret: usize,
    /// Preview paragraph index being edited, if any.
    pub preview_block: Option<usize>,
}

#[derive(Clone, Debug, Default)]
pub struct DocUndo {
    undo: Vec<UndoEntry>,
    redo: Vec<UndoEntry>,
    last_snapshot_ms: Option<u64>,
}

const MAX_ENTRIES: usize = 100;
const MAX_BYTES: usize = 32 * 1024 * 1024;
pub const COALESCE_MS: u64 = 800;

impl DocUndo {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the state BEFORE a mutation. Returns true when a
    /// step was actually pushed (a real mutation branch: redo is
    /// cleared). Coalesced typing and no-op duplicates push
    /// nothing and leave redo alone.
    pub fn snapshot(
        &mut self,
        text: &str,
        caret: usize,
        preview_block: Option<usize>,
        force: bool,
        now_ms: u64,
    ) -> bool {
        if !force
            && self
                .last_snapshot_ms
                .is_some_and(|at| now_ms.saturating_sub(at) < COALESCE_MS)
        {
            return false;
        }
        if self.undo.last().is_some_and(|held| held.text == text) {
            return false;
        }
        self.last_snapshot_ms = Some(now_ms);
        self.undo.push(UndoEntry {
            text: text.to_owned(),
            caret,
            preview_block,
        });
        while self.undo.len() > MAX_ENTRIES
            || self
                .undo
                .iter()
                .map(|entry| entry.text.len())
                .sum::<usize>()
                > MAX_BYTES
        {
            if self.undo.len() <= 1 {
                break;
            }
            self.undo.remove(0);
        }
        self.redo.clear();
        true
    }

    /// Steps back: `current` is the live state, pushed to redo.
    pub fn undo(&mut self, current: UndoEntry) -> Option<UndoEntry> {
        let entry = self.undo.pop()?;
        if entry.text != current.text {
            self.redo.push(current);
        }
        self.last_snapshot_ms = None;
        Some(entry)
    }

    pub fn redo(&mut self, current: UndoEntry) -> Option<UndoEntry> {
        let entry = self.redo.pop()?;
        if entry.text != current.text {
            self.undo.push(current);
        }
        self.last_snapshot_ms = None;
        Some(entry)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

/// Does a change deserve its own undo step (paste, format,
/// replace) rather than coalescing with surrounding typing?
/// Large or multi-line diffs do; single keystrokes do not.
pub fn change_is_step(before: &str, after: &str) -> bool {
    let mut prefix = before
        .bytes()
        .zip(after.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    // Equal lead bytes can end mid-character (é vs è).
    while prefix > 0 && (!before.is_char_boundary(prefix) || !after.is_char_boundary(prefix)) {
        prefix -= 1;
    }
    let mut suffix = before[prefix..]
        .bytes()
        .rev()
        .zip(after[prefix..].bytes().rev())
        .take_while(|(a, b)| a == b)
        .count();
    while suffix > 0
        && (!before.is_char_boundary(before.len() - suffix)
            || !after.is_char_boundary(after.len() - suffix))
    {
        suffix -= 1;
    }
    let removed = &before[prefix..before.len() - suffix];
    let inserted = &after[prefix..after.len() - suffix];
    removed.chars().count() + inserted.chars().count() > 20
        || removed.contains('\n') && removed.chars().count() > 1
        || inserted.contains('\n') && inserted.chars().count() > 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(text: &str) -> UndoEntry {
        UndoEntry {
            text: text.to_owned(),
            caret: text.len(),
            preview_block: None,
        }
    }

    #[test]
    fn typing_coalesces_and_undo_redo_round_trip() {
        let mut stack = DocUndo::new();
        assert!(stack.snapshot("", 0, None, false, 0));
        // Keystrokes inside the window coalesce into one step.
        assert!(!stack.snapshot("h", 1, None, false, 100));
        assert!(!stack.snapshot("he", 2, None, false, 200));
        // After the window a new step starts.
        assert!(stack.snapshot("hello", 5, None, false, 2_000));
        let back = stack.undo(entry("hello world")).unwrap();
        assert_eq!(back.text, "hello");
        let back = stack.undo(entry("hello")).unwrap();
        assert_eq!(back.text, "");
        assert!(stack.undo(entry("")).is_none());
        let forward = stack.redo(entry("")).unwrap();
        assert_eq!(forward.text, "hello");
        // New mutation branch clears redo.
        assert!(stack.snapshot("hello!", 6, None, true, 3_000));
        assert!(!stack.can_redo());
    }

    #[test]
    fn duplicate_and_noop_snapshots_keep_redo() {
        let mut stack = DocUndo::new();
        assert!(stack.snapshot("a", 1, None, true, 0));
        // Duplicate of the top entry: no second push.
        assert!(!stack.snapshot("a", 1, None, true, 10));
        stack.undo(entry("ab"));
        assert!(stack.can_redo());
        // A real new branch clears redo.
        assert!(stack.snapshot("a", 1, None, false, 1_000));
        assert!(!stack.can_redo());
        assert!(!stack.snapshot("ax", 2, None, false, 1_100));
    }

    #[test]
    fn caret_and_preview_block_are_restored() {
        let mut stack = DocUndo::new();
        stack.snapshot("one\n\ntwo", 7, Some(1), true, 0);
        let back = stack.undo(entry("one\n\ntwo!")).unwrap();
        assert_eq!(back.caret, 7);
        assert_eq!(back.preview_block, Some(1));
    }

    #[test]
    fn consecutive_undo_walks_back_never_ping_pongs() {
        let mut stack = DocUndo::new();
        stack.snapshot("a", 1, None, true, 0);
        stack.snapshot("ab", 2, None, true, 1_000);
        stack.snapshot("abc", 3, None, true, 2_000);
        assert_eq!(stack.undo(entry("abcd")).unwrap().text, "abc");
        assert_eq!(stack.undo(entry("abc")).unwrap().text, "ab");
        assert_eq!(stack.undo(entry("ab")).unwrap().text, "a");
        assert!(stack.undo(entry("a")).is_none());
        // Only redo brings text forward again.
        assert_eq!(stack.redo(entry("a")).unwrap().text, "ab");
        assert_eq!(stack.redo(entry("ab")).unwrap().text, "abc");
    }

    #[test]
    fn step_detection() {
        assert!(!change_is_step("hello", "helloo"));
        assert!(!change_is_step("hello", "hell"));
        assert!(change_is_step("hello", "hello, this is a pasted sentence"));
        assert!(change_is_step("a\nb\nc", "a\nc"));
        assert!(!change_is_step("a", "a\n"));
    }
}
