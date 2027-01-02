//! Plain-text side of a document: byte decoding, block segmentation,
//! stable block identifiers, and pure Markdown formatting logic
//! ([`format`]). Nothing here knows about files or UI.

pub mod assist;
mod blocks;
pub mod code;
pub mod code_builtins;
pub mod desk;
pub mod export;
pub mod format;
pub mod knowledge;
pub mod polish;
pub mod print;
pub mod productivity;
mod text;
pub mod undo;
pub mod writing;

pub use blocks::{Block, BlockId, reconcile, split};
pub use format::{
    BlockTemplate, ColumnAlign, EdgeStyle, Heading, InlineFormat, ListKind, MathToken,
    MermaidDiagnostic, MermaidDiagram, MermaidEdge, MermaidKind, MermaidMessage, MermaidNode,
    MermaidParticipant, MermaidProblem, MessageArrow, NodeShape, Table, TextAlign, WordCounter,
    heading_slug, headings, insert_block_template, make_table, mermaid_diagnostics, parse_math,
    parse_mermaid, parse_table, render_table, set_align, set_heading, table_add_col, table_add_row,
    table_block_range, table_delete_col, table_delete_row, table_set_align_col, toc, toggle_inline,
    toggle_list, toggle_quote, word_count, word_count_range,
};
pub use polish::{
    DropKind, FileSizeClass, HUGE_FILE_BYTES, LARGE_FILE_BYTES, drop_kind, drop_markdown,
    file_size_class, pinyin_initial, pinyin_initials, search_matches_pinyin,
    tabular_to_markdown_table, throttle_due,
};
pub use text::{
    DecodeError, Encoding, LineEnding, TextFormat, decode, encode, encode_checked,
    unencodable_chars,
};
