//! Markdown formatting commands: ribbon 开始/插入 groups, shortcuts,
//! glass-menu format items and tool search all funnel through
//! `Command` dispatch into `apply_format` here. The text transforms
//! themselves are pure functions in `eirvan_document::format`
//! (selected text gets marks, pressing again removes them, no
//! selection inserts a template with the placeholder selected).
//!
//! Target surface: while a preview paragraph holds the caret the
//! format lands in that focus paragraph (preview mode and
//! source+preview both write live) — the paragraph shows display
//! text only, so the transform runs on the hidden source through
//! the wysiwyg markup model and folds back; otherwise the source
//! editor's selection is used and the preview re-renders from
//! the synced session text.

use std::ops::Range;

use eirvan_document::{
    BlockTemplate, ColumnAlign, InlineFormat, ListKind, TextAlign, insert_block_template,
    make_table, parse_table, render_table, set_align, set_heading, table_add_col, table_add_row,
    table_delete_col, table_delete_row, table_set_align_col, toc, toggle_inline, toggle_list,
    toggle_quote, word_count_range,
};
use eirvan_i18n::{t, tf};
use gpui::{
    Context, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::Input,
    v_flex,
};

use super::{Command, EditorView, Mode, TableOpKind};

/// One formatting operation, modeled once for every entry point.
pub(super) enum FormatOp {
    Inline(InlineFormat),
    Heading(u8),
    List(ListKind),
    Quote,
    Align(TextAlign),
    Template(BlockTemplate),
    /// Raw block body inserted verbatim (score templates,
    /// MusicXML import, gongche/tab conversion).
    RawBlock(String),
    /// Callout card by id: wraps the selection (each line
    /// quoted) or inserts an empty card with the caret in the
    /// body — never selects the whole card, so typing cannot
    /// overwrite it.
    Callout(String),
    Toc,
    Table(usize, usize),
}

fn transform(text: &str, range: Range<usize>, op: &FormatOp) -> (String, Range<usize>) {
    match op {
        FormatOp::Inline(format) => toggle_inline(text, range, *format),
        FormatOp::Heading(level) => set_heading(text, range.start, *level),
        FormatOp::List(kind) => toggle_list(text, range, *kind),
        FormatOp::Quote => toggle_quote(text, range),
        FormatOp::Align(align) => set_align(text, range, *align),
        FormatOp::Template(template) => insert_block_template(text, range, template),
        FormatOp::RawBlock(body) => insert_block(text, range, body),
        FormatOp::Callout(id) => {
            let selected = &text[range.clone()];
            if selected.trim().is_empty() {
                let body = format!("> [!{id}]\n> ");
                let caret = body.len();
                insert_block_caret(text, range, &body, caret)
            } else {
                let mut body = format!("> [!{id}]");
                for line in selected.lines() {
                    body.push_str("\n> ");
                    body.push_str(line);
                }
                let caret = body.len();
                insert_block_caret(text, range, &body, caret)
            }
        }
        FormatOp::Toc => {
            let directory = toc(text);
            let body = if directory.is_empty() {
                t("（暂无标题，添加标题后可生成目录）").to_owned()
            } else {
                directory
            };
            insert_block(text, range, &body)
        }
        FormatOp::Table(rows, cols) => {
            let table = make_table(*rows, *cols);
            let (new_text, selection) = insert_block(text, range, &table);
            // Select the first header cell so typing starts there.
            let header = table.lines().next().unwrap_or("");
            let cell_at = header.find('列').unwrap_or(2);
            let cell_len = header[cell_at..]
                .find([' ', '|'])
                .unwrap_or(header.len() - cell_at);
            let at = selection.start + cell_at;
            (new_text, at..at + cell_len)
        }
    }
}

/// Inserts a block body at `range` with blank lines around it as
/// needed (same spacing rule as the document crate templates) and
/// selects the inserted body.
fn insert_block_caret(
    text: &str,
    range: Range<usize>,
    body: &str,
    caret_offset: usize,
) -> (String, Range<usize>) {
    let (out, selection) = insert_block(text, range, body);
    let at = selection.start + caret_offset.min(body.len());
    (out, at..at)
}

fn insert_block(text: &str, range: Range<usize>, body: &str) -> (String, Range<usize>) {
    let start = range.start.min(text.len());
    let end = range.end.min(text.len()).max(start);
    let prefix = if start == 0 || text[..start].ends_with("\n\n") {
        ""
    } else if text[..start].ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    let suffix = if end >= text.len() || text[end..].starts_with("\n\n") {
        ""
    } else if text[end..].starts_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    let mut out = String::with_capacity(text.len() + body.len() + 4);
    out.push_str(&text[..start]);
    out.push_str(prefix);
    let body_at = out.len();
    out.push_str(body);
    out.push_str(suffix);
    out.push_str(&text[end..]);
    (out, body_at..body_at + body.len())
}

impl EditorView {
    /// Applies one formatting operation to the active editing
    /// surface (the preview focus paragraph while it holds the
    /// caret, else the source editor) and restores focus +
    /// selection.
    /// Ribbon toggle state: is `format` active at the caret /
    /// selection (Word-style pressed button)? Preview: the
    /// markup model's styled spans; source: marker scan.
    pub(super) fn inline_format_active(
        &self,
        format: InlineFormat,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.folder_active {
            return false;
        }
        if self.tab().preview_editing.is_some() {
            let Some(markup) = self.preview_markup.as_ref() else {
                return false;
            };
            let selection = self.block_editor.read(cx).selected_range();
            return markup.styled_spans().iter().any(|(range, style)| {
                let on = match format {
                    InlineFormat::Bold => style.bold,
                    InlineFormat::Italic => style.italic,
                    InlineFormat::Underline => style.underline,
                    InlineFormat::Strikethrough => style.strike,
                    InlineFormat::Highlight => style.highlight,
                    InlineFormat::Superscript => style.sup,
                    InlineFormat::Subscript => style.sub,
                    InlineFormat::InlineCode => style.code,
                    _ => false,
                };
                on && range.start <= selection.end && selection.start <= range.end
            });
        }
        let editor = self.tab().editor.clone();
        let text = editor.read(cx).value().to_string();
        let range = editor.read(cx).selected_range();
        let (open, close) = format.markers();
        // Selection hugged by / containing the markers, or caret
        // inside a span (marker parity on the line).
        if text[..range.start].ends_with(open) && text[range.end..].starts_with(close) {
            return true;
        }
        let line_start = text[..range.start].rfind('\n').map_or(0, |at| at + 1);
        let before = &text[line_start..range.start];
        if open == close {
            before.matches(open).count() % 2 == 1
        } else {
            before.matches(open).count() > before.matches(close).count()
        }
    }

    pub(super) fn apply_format(
        &mut self,
        op: FormatOp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.folder_active {
            self.report(t("先打开一个文档再使用格式功能"), cx);
            return;
        }
        // Click feedback for the invisible-state case: no
        // selection + inline format toggles the format of the
        // NEXT typed text (Word logic); say so, or it looks
        // like nothing happened. Only when the transform
        // actually changed something (below).
        let empty_inline = matches!(op, FormatOp::Inline(_))
            && if self.tab().preview_editing.is_some() {
                self.block_editor.read(cx).selected_range().is_empty()
            } else {
                self.tab().editor.read(cx).selected_range().is_empty()
            };
        // Block inserts (code/mindmap/mermaid/score/table/rule/
        // toc) while a preview paragraph holds the caret must
        // become their OWN block in the document (Typora logic),
        // not fence text nested inside the paragraph — nested,
        // the pill bar / live render below never recognised the
        // block (the mindmap/code "same bug" report). Map the
        // paragraph selection into document coordinates, leave
        // paragraph edit, and fall through to the document path
        // below, which enters the new block for typing.
        let block_insert = matches!(
            &op,
            FormatOp::Template(
                BlockTemplate::CodeBlock { .. }
                    | BlockTemplate::MermaidFlowchart
                    | BlockTemplate::MermaidSequence
                    | BlockTemplate::HorizontalRule
                    | BlockTemplate::MathBlock
            ) | FormatOp::RawBlock(_)
                | FormatOp::Callout(_)
                | FormatOp::Table(..)
                | FormatOp::Toc
        );
        let mut was_preview_editing = false;
        if block_insert
            && let Some(index) = self.tab().preview_editing
            && let Some(markup) = self.preview_markup.as_ref()
        {
            was_preview_editing = true;
            let display_range = self.block_editor.read(cx).selected_range();
            let range = markup.display_range_to_source(display_range);
            let block_start = self.tab().session.block_byte_range(index).start;
            let doc_range = block_start + range.start..block_start + range.end;
            self.tab_mut().preview_editing = None;
            self.tab_mut().preview_edit_insert = false;
            self.preview_markup = None;
            self.preview_markup_tab = None;
            let editor = self.tab().editor.clone();
            editor.update(cx, |editor, cx| {
                editor.set_selected_range(doc_range, cx);
            });
        }
        if self.tab().preview_editing.is_some() {
            // WYSIWYG: the block editor holds display text with
            // no syntax characters. The format transform runs on
            // the hidden source (display selection mapped inside
            // its markers, so toggles see them), then the result
            // folds back to display text — the user only ever
            // sees the rendered form change.
            let Some(markup) = self.preview_markup.as_ref() else {
                cx.notify();
                return;
            };
            let text = markup.source().to_owned();
            let display_range = self.block_editor.read(cx).selected_range();
            let range = markup.display_range_to_source(display_range);
            let (new_text, selection) = transform(&text, range, &op);
            if new_text != text {
                self.doc_snapshot(true, cx);
                if empty_inline {
                    self.report(t("已切换后续输入格式，直接打字即可，再点一次取消"), cx);
                }
                let markup = super::wysiwyg::HiddenMarkup::parse(&new_text);
                let display = markup.display().to_owned();
                let display_selection = markup.source_to_display(selection.start)
                    ..markup.source_to_display(selection.end);
                self.preview_markup = Some(markup);
                let editor = self.block_editor.clone();
                editor.update(cx, |editor, cx| {
                    editor.set_value(display, window, cx);
                    editor.set_selected_range(display_selection, cx);
                    editor.focus(window, cx);
                });
                self.apply_block_source(&new_text, selection.end, window, cx);
            } else {
                let editor = self.block_editor.clone();
                editor.update(cx, |editor, cx| editor.focus(window, cx));
            }
            cx.notify();
            return;
        }
        let editor = self.tab().editor.clone();
        let text = editor.read(cx).value().to_string();
        let range = editor.read(cx).selected_range();
        let (new_text, selection) = transform(&text, range, &op);
        let inserted_code = matches!(
            &op,
            FormatOp::Template(
                BlockTemplate::CodeBlock { .. }
                    | BlockTemplate::MermaidFlowchart
                    | BlockTemplate::MermaidSequence
            ) | FormatOp::RawBlock(_)
                | FormatOp::Callout(_)
                | FormatOp::Table(..)
        ) && (self.tab().mode == Mode::Preview || was_preview_editing);
        if new_text != text {
            self.doc_snapshot(true, cx);
            if empty_inline {
                self.report(t("已切换后续输入格式，直接打字即可，再点一次取消"), cx);
            }
            editor.update(cx, |editor, cx| {
                editor.set_value(new_text.clone(), window, cx);
                editor.set_selected_range(selection.clone(), cx);
            });
            if inserted_code {
                // Typora-style: inserting a code block in preview
                // puts the caret INSIDE the empty block at once
                // (it used to render a placeholder block with no
                // caret, so typing went nowhere / into "代码").
                self.tab_mut().session.set_text(&new_text);
                let mut offset = 0usize;
                let mut target = None;
                for (index, block) in self.tab().session.blocks().iter().enumerate() {
                    let end = offset + block.text.len();
                    if selection.start < end || index + 1 == self.tab().session.blocks().len() {
                        target = Some((index, selection.start.saturating_sub(offset)));
                        break;
                    }
                    offset = end;
                }
                if let Some((index, local)) = target {
                    self.start_block_edit(index, Some(local), window, cx);
                    cx.notify();
                    return;
                }
            }
        }
        // Keep the user where they are: in preview mode the block
        // click is the editing entry, so do not steal focus to the
        // hidden source editor; in source modes refocus it.
        if self.tab().mode == Mode::Source {
            editor.update(cx, |editor, cx| editor.focus(window, cx));
        }
        cx.notify();
    }

    /// Replaces one preview paragraph's text (table sync edits,
    /// task checkbox toggles) and syncs the source editor, exactly
    /// like a focus-paragraph edit, so source and preview never
    /// drift.
    pub(super) fn replace_block(
        &mut self,
        index: usize,
        new_block: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let blocks = self.tab().session.blocks();
        if index >= blocks.len() {
            return;
        }
        let edited = format!("{}\n\n", new_block.trim_end());
        let mut text = String::new();
        for (i, block) in blocks.iter().enumerate() {
            if i == index {
                text.push_str(&edited);
            } else {
                text.push_str(&block.text);
            }
        }
        if text == self.tab().session.text() {
            return;
        }
        self.doc_snapshot(true, cx);
        self.tab_mut().session.set_text(&text);
        let editor = self.tab().editor.clone();
        let selection = editor.read(cx).selected_range();
        editor.update(cx, |editor, cx| {
            editor.set_value(text, window, cx);
            let end = editor.value().len();
            let selection = selection.start.min(end)..selection.end.min(end);
            editor.set_selected_range(selection, cx);
        });
        cx.notify();
    }

    /// Table sync edit from the preview table toolbar: parse the
    /// block, apply the pure table operation, write it back.
    pub(super) fn table_op(
        &mut self,
        index: usize,
        op: TableOpKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(block) = self.tab().session.blocks().get(index).cloned() else {
            return;
        };
        let Some(table) = parse_table(block.text.trim()) else {
            self.report(t("这一段不是表格"), cx);
            return;
        };
        let rows = table.rows();
        let cols = table.cols();
        // Clicked cell targets the operation (Word logic): add
        // below/right of it, delete its row/column, align its
        // column. No cell clicked: append/delete at the end and
        // align every column so the change is visible.
        let cell = if self.selected_table == Some(index) {
            self.selected_table_cell
        } else {
            None
        };
        let next = match op {
            TableOpKind::AddRow => {
                table_add_row(&table, cell.map_or(rows, |(row, _)| (row + 1).min(rows)))
            }
            TableOpKind::AddCol => {
                table_add_col(&table, cell.map_or(cols, |(_, col)| (col + 1).min(cols)))
            }
            TableOpKind::DeleteRow => table_delete_row(
                &table,
                cell.map_or(rows.saturating_sub(1), |(row, _)| row.min(rows - 1)),
            ),
            TableOpKind::DeleteCol => table_delete_col(
                &table,
                cell.map_or(cols.saturating_sub(1), |(_, col)| col.min(cols - 1)),
            ),
            TableOpKind::AlignCol(align) => match cell {
                Some((_, col)) => table_set_align_col(&table, col.min(cols - 1), align),
                None => {
                    let mut next = table.clone();
                    for col in 0..cols {
                        next = table_set_align_col(&next, col, align);
                    }
                    next
                }
            },
        };
        if next == table {
            self.report(
                if matches!(op, TableOpKind::DeleteRow) && cell.is_some_and(|(row, _)| row == 0) {
                    t("表头行不能删，先点一个内容行再删")
                } else {
                    t("表格已经是最小了，不能再删")
                },
                cx,
            );
            return;
        }
        self.replace_block(index, &render_table(&next), window, cx);
    }

    /// Task-list checkbox click in the preview: flips `- [ ]` /
    /// `- [x]` on that line of the block, source syncs live.
    pub(super) fn toggle_task(
        &mut self,
        index: usize,
        line: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(block) = self.tab().session.blocks().get(index).cloned() else {
            return;
        };
        let mut lines: Vec<String> = block.text.trim_end().lines().map(str::to_owned).collect();
        let Some(target) = lines.get_mut(line) else {
            return;
        };
        if target.contains("- [ ]") {
            *target = target.replacen("- [ ]", "- [x]", 1);
        } else if target.contains("- [x]") || target.contains("- [X]") {
            *target = target
                .replacen("- [x]", "- [ ]", 1)
                .replacen("- [X]", "- [ ]", 1);
        } else {
            return;
        }
        self.replace_block(index, &lines.join("\n"), window, cx);
    }

    /// Status-bar word count: selection (when any) over total,
    /// counted locally from the editing surface — no plugin, no
    /// clipboard. Returns None when the remote switch is off.
    pub(super) fn word_count_label(&self, cx: &Context<Self>) -> Option<String> {
        if !self.feature("word_count", cx) {
            return None;
        }
        // Total from the revision cache; the selection counts
        // only its own range over the blocks. This used to join
        // the whole document twice and scan it on every render
        // (22ms/frame at 100k lines — every animation and
        // workspace-resize frame paid it).
        let (total_words, _) = self.tab().word_count();
        let (range, in_preview) = if self.tab().preview_editing.is_some() {
            (self.block_editor.read(cx).selected_range(), true)
        } else {
            (self.tab().editor.read(cx).selected_range(), false)
        };
        if range.is_empty() {
            Some(tf("共 {total} 字", &[("total", total_words.to_string())]))
        } else {
            let (selected_words, _) = if in_preview {
                word_count_range(&self.block_editor.read(cx).value(), range)
            } else {
                self.tab().session.word_count_range(range)
            };
            Some(tf(
                "已选 {selected} / 共 {total} 字",
                &[
                    ("selected", selected_words.to_string()),
                    ("total", total_words.to_string()),
                ],
            ))
        }
    }

    /// Selection signature for realtime word-count refresh: the
    /// component has no selection-change event, so root mouse/key
    /// handlers compare this and notify only when it moves.
    pub(super) fn selection_signature(&self, cx: &Context<Self>) -> (usize, usize, usize) {
        let range = if self.tab().preview_editing.is_some() {
            self.block_editor.read(cx).selected_range()
        } else {
            self.tab().editor.read(cx).selected_range()
        };
        (self.active, range.start, range.end)
    }

    /// Settings row: preview table row height slider (segment
    /// track 24..=64px) with a live sample table to try it on.
    pub(super) fn table_height_settings_row(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let height = self.shared.settings().clamped_table_row_height();
        let theme = cx.theme().clone();
        let mut track = h_flex().gap_0p5().items_center();
        for step in 0..=10usize {
            let value = 24. + step as f32 * 4.;
            let lit = value <= height + 0.1;
            track = track.child(
                div()
                    .id(("table-height-seg", step))
                    .w(px(16.))
                    .h(px(10.))
                    .rounded_full()
                    .bg(if lit {
                        theme.primary
                    } else {
                        theme.muted.opacity(0.5)
                    })
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            this.dispatch(Command::TableRowHeight(value), window, cx);
                        }),
                    )
                    .on_mouse_move(cx.listener(
                        move |this, event: &gpui::MouseMoveEvent, window, cx| {
                            if event.pressed_button == Some(MouseButton::Left) {
                                this.dispatch(Command::TableRowHeight(value), window, cx);
                            }
                        },
                    )),
            );
        }
        let sample_row = |label: &'static str, header: bool| {
            h_flex()
                .items_stretch()
                .when(header, |this| this.bg(theme.primary.opacity(0.10)))
                .child(
                    div()
                        .flex_1()
                        .min_h(px(height))
                        .px_2()
                        .flex()
                        .items_center()
                        .text_xs()
                        .child(t(label)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h(px(height))
                        .px_2()
                        .flex()
                        .items_center()
                        .text_xs()
                        .border_l_1()
                        .border_color(theme.border.opacity(0.45))
                        .child(t("示例")),
                )
        };
        v_flex()
            .gap_1()
            .py_1()
            .child(
                h_flex()
                    .items_center()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(160.))
                            .child(div().text_sm().child(t("表格行高")))
                            .child(div().text_xs().text_color(theme.muted_foreground).child(tf(
                                "当前 {height}px，预览表格每行高度，点滑杆试",
                                &[("height", format!("{height:.0}"))],
                            ))),
                    )
                    .child(track),
            )
            .child(
                v_flex()
                    .rounded(px(super::design::radius::CARD))
                    .border_1()
                    .border_color(theme.border.opacity(0.72))
                    .overflow_hidden()
                    .child(sample_row("表头", true))
                    .child(
                        sample_row("内容", false)
                            .border_t_1()
                            .border_color(theme.border.opacity(0.45)),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn table_picker_overlay(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let (rows, cols) = self.table_picker.unwrap_or((3, 3));
        // Releasing the drag anywhere on the grid (gaps
        // included) inserts the hovered size; before, only a
        // release exactly on a cell inserted.
        let mut grid = v_flex().gap_0p5().on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _, window, cx| {
                if let Some((rows, cols)) = this.table_picker {
                    this.dispatch(Command::InsertTable(rows, cols), window, cx);
                }
            }),
        );
        for row in 1..=8usize {
            let mut line = h_flex().gap_0p5();
            for col in 1..=8usize {
                let lit = row <= rows && col <= cols;
                line = line.child(
                    div()
                        .id(("table-picker-cell", row * 16 + col))
                        .flex_none()
                        .w(px(26.))
                        .h(px(20.))
                        .rounded_sm()
                        .border_1()
                        .border_color(if lit {
                            cx.theme().primary
                        } else {
                            cx.theme().border.opacity(0.4)
                        })
                        .bg(if lit {
                            cx.theme().primary.opacity(0.35)
                        } else {
                            cx.theme().muted.opacity(0.25)
                        })
                        .on_mouse_move(cx.listener(move |this, _, window, cx| {
                            if this.table_picker != Some((row, col)) {
                                this.dispatch(Command::TablePickerHover(row, col), window, cx);
                            }
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.dispatch(Command::TablePickerHover(row, col), window, cx);
                            }),
                        )
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                let (rows, cols) = this.table_picker.unwrap_or((row, col));
                                this.dispatch(Command::InsertTable(rows, cols), window, cx);
                            }),
                        ),
                );
            }
            grid = grid.child(line);
        }
        let stepper = |id: &'static str,
                       label: &'static str,
                       rows: usize,
                       cols: usize,
                       cx: &mut Context<Self>| {
            Button::new(id)
                .ghost()
                .small()
                .label(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.dispatch(Command::TablePickerHover(rows, cols), window, cx);
                }))
        };
        let body = v_flex()
            .gap_2()
            .child(div().text_sm().child(tf(
                "{rows} 行 × {cols} 列（第一行是表头）",
                &[("rows", rows.to_string()), ("cols", cols.to_string())],
            )))
            .child(grid)
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(div().text_xs().child(t("行")))
                    .child(stepper(
                        "table-rows-minus",
                        "−",
                        rows.saturating_sub(1).max(1),
                        cols,
                        cx,
                    ))
                    .child(stepper(
                        "table-rows-plus",
                        "+",
                        (rows + 1).min(20),
                        cols,
                        cx,
                    ))
                    .child(div().text_xs().child(t("列")))
                    .child(stepper(
                        "table-cols-minus",
                        "−",
                        rows,
                        cols.saturating_sub(1).max(1),
                        cx,
                    ))
                    .child(stepper(
                        "table-cols-plus",
                        "+",
                        rows,
                        (cols + 1).min(12),
                        cx,
                    )),
            )
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(div().text_xs().child(t("行数")))
                    .child(
                        div()
                            .w(px(64.))
                            .child(Input::new(&self.table_rows_input).cleanable(true).small()),
                    )
                    .child(div().text_xs().child(t("列数")))
                    .child(
                        div()
                            .w(px(64.))
                            .child(Input::new(&self.table_cols_input).cleanable(true).small()),
                    )
                    .child(div().text_xs().child(t("填数字后点插入表格"))),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("table-picker-cancel")
                            .ghost()
                            .small()
                            .label(t("取消"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::CancelDialog, window, cx);
                            })),
                    )
                    .child(
                        Button::new("table-picker-insert")
                            .small()
                            .label(t("插入表格"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                // Typed numbers win over the grid
                                // when they parse in range.
                                let typed_rows = this
                                    .table_rows_input
                                    .read(cx)
                                    .value()
                                    .trim()
                                    .parse::<usize>()
                                    .ok()
                                    .filter(|n| (1..=20).contains(n));
                                let typed_cols = this
                                    .table_cols_input
                                    .read(cx)
                                    .value()
                                    .trim()
                                    .parse::<usize>()
                                    .ok()
                                    .filter(|n| (1..=12).contains(n));
                                this.dispatch(
                                    Command::InsertTable(
                                        typed_rows.unwrap_or(rows),
                                        typed_cols.unwrap_or(cols),
                                    ),
                                    window,
                                    cx,
                                );
                            })),
                    ),
            );
        self.dialog_overlay(t("插入表格"), body.into_any_element(), cx)
    }
}

/// Column alignment choices for the table toolbar, in cycle order.
pub(super) const TABLE_ALIGNS: [(ColumnAlign, &str); 3] = [
    (ColumnAlign::Left, "左对齐列"),
    (ColumnAlign::Center, "居中列"),
    (ColumnAlign::Right, "右对齐列"),
];
