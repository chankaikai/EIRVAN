//! Code blocks in the preview: pill bar (language picker on the
//! left, copy-code / copy-as-transparent-PNG split pill on the
//! right), self-written syntax highlighting painted with theme
//! colours, mind-map / Graphviz diagrams drawn natively,
//! structural diagnostics under the block, and keyword /
//! snippet / symbol completion while editing a code block
//! (preview focus paragraph or source editor).
//!
//! Motion (emilkowalski rules, paired entrance/exit): the
//! language dropdown drops from its pill (starts tucked toward
//! the pill, strong ease-out, 160ms) and exits back along the
//! same path faster (EXIT); the completion list rises from the
//! bottom edge and sinks back the same way. Both are
//! interruptible — reopening mid-exit cancels the exit, closing
//! mid-entrance starts the exit immediately, and a sequence
//! number keeps stale exit timers from removing a reopened
//! surface. Reduced motion fades only; off is instant.

use super::*;
use eirvan_document::code::{
    CodeKind, CodeProblem, Completion, CompletionKind, CompletionSource as CandidateSource,
    Diagram, FencedCode, TokenKind, apply_completion, completion_prefix, completions, diagnostics,
    diagram_for, fence_at, language, parse_fence, search_languages, set_fence_language, tokenize,
};
use gpui::{
    AnimationExt as _, Hsla, InteractiveElement as _, IntoElement, MouseButton, PathBuilder,
    Pixels, Point, StatefulInteractiveElement as _, Styled as _, WeakEntity, canvas, deferred, div,
    point, prelude::FluentBuilder as _, px,
};
use gpui_component::{ActiveTheme as _, Sizable as _, h_flex, input::Input, theme::Theme, v_flex};

/// Language-picker dropdown state (one at a time).
#[derive(Clone)]
pub(super) struct LangPicker {
    pub block: usize,
    pub selected: usize,
    pub closing: bool,
    pub seq: u64,
    pub scroll: gpui::ScrollHandle,
}

/// Where a completion session is editing.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CompletionSurface {
    /// Preview focus paragraph (block_editor).
    PreviewBlock,
    /// Source editor, caret inside a fence.
    Source,
}

/// Completion dropdown state.
pub(super) struct CodeCompletion {
    pub source: CompletionSurface,
    pub lang_id: String,
    /// Prefix range in the edited text (whole block / document).
    pub prefix_start: usize,
    pub cursor: usize,
    /// The prefix the list is filtered by (Esc dismisses at
    /// this prefix; typing a different one reopens).
    pub prefix: String,
    pub items: Vec<Completion>,
    pub selected: usize,
    pub closing: bool,
    pub seq: u64,
}

/// All code-block UI state for one window.
#[derive(Default)]
pub(super) struct CodeUi {
    pub picker: Option<LangPicker>,
    pub completion: Option<CodeCompletion>,
    pub seq: u64,
    /// Prefix at which completion was just accepted/dismissed;
    /// the change event from applying a pick must not reopen
    /// the list over its own result. Typing a different prefix
    /// clears it.
    pub dismissed_prefix: Option<String>,
    /// Last known caret (x, top, bottom) in window coords,
    /// captured on typing/cursor moves. The overlay renders
    /// before the input's prepaint, so fresh geometry can be
    /// missing on the frame completion opens; the cache keeps
    /// the panel at the caret instead of a fallback corner.
    pub caret_cache: Option<(f32, f32, f32)>,
}

impl CodeUi {
    fn next_seq(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }
}

// ---- Motion poses (pure, unit-tested) ----

/// Dropdown entrance pose: (vertical offset px, opacity). The
/// menu starts tucked up toward its pill (negative offset,
/// origin at the pill) and settles down into place.
pub(super) fn dropdown_pose(t: f32, mode: eirvan_settings::AnimationMode) -> (f32, f32) {
    use eirvan_settings::AnimationMode;
    match mode {
        AnimationMode::Full => (
            -(1. - design::ease_out_strong(t)) * 6.,
            design::ease_out_strong((t * 1.8).min(1.)),
        ),
        AnimationMode::Reduced => (0., design::ease_out_strong(t)),
        AnimationMode::Off => (0., 1.),
    }
}

/// Completion list entrance pose: rises from below (it is
/// anchored to the bottom edge), same curve family.
pub(super) fn completion_pose(t: f32, mode: eirvan_settings::AnimationMode) -> (f32, f32) {
    use eirvan_settings::AnimationMode;
    match mode {
        AnimationMode::Full => (
            (1. - design::ease_out_strong(t)) * 8.,
            design::ease_out_strong((t * 1.8).min(1.)),
        ),
        AnimationMode::Reduced => (0., design::ease_out_strong(t)),
        AnimationMode::Off => (0., 1.),
    }
}

/// Motion settings snapshot (mode + scaled durations), so
/// preview list items can animate without holding the view.
#[derive(Clone, Copy)]
pub(super) struct MotionCtx {
    pub mode: eirvan_settings::AnimationMode,
    pub menu: Duration,
    pub exit: Duration,
}

impl EditorView {
    pub(super) fn code_motion_ctx(&self, cx: &App) -> MotionCtx {
        MotionCtx {
            mode: self.motion_mode(cx),
            menu: self.motion_duration(design::duration::MENU, cx),
            exit: self.motion_duration(design::duration::EXIT, cx),
        }
    }
}

/// Wrap an element in the paired open/close animation: entrance
/// along `pose`, exit back along the same path at EXIT speed.
/// `closing` flips the direction; the caller removes the
/// element after EXIT (seq-guarded), and reopening simply
/// renders the entrance again — exits never queue.
fn paired_motion<E>(
    motion: MotionCtx,
    id: &'static str,
    seq: u64,
    closing: bool,
    pose: fn(f32, eirvan_settings::AnimationMode) -> (f32, f32),
    element: E,
) -> gpui::AnimationElement<E>
where
    E: IntoElement + gpui::Styled + 'static,
{
    let mode = motion.mode;
    if closing {
        element.with_animation(
            (id, seq as usize),
            gpui::Animation::new(motion.exit),
            move |element, t| {
                let (dy, opacity) = pose(1. - t, mode);
                element.mt(px(dy)).opacity(opacity)
            },
        )
    } else {
        element.with_animation(
            (id, seq as usize),
            gpui::Animation::new(motion.menu),
            move |element, t| {
                let (dy, opacity) = pose(t, mode);
                element.mt(px(dy)).opacity(opacity)
            },
        )
    }
}

/// Display name for a fence info string, including the score
/// kinds the language registry does not carry (abc/tab/gongche
/// used to fall back to 纯文本 on the pill, and could never be
/// picked back once changed away).
pub(super) fn fence_lang_name(info: &str) -> String {
    match info.trim().to_ascii_lowercase().as_str() {
        "abc" => t("ABC 乐谱").to_owned(),
        "tab" | "guitar-tab" | "guitartab" | "guitar" => t("吉他六线谱").to_owned(),
        "gongche" | "gong-chi" | "工尺谱" | "工尺" => t("工尺谱").to_owned(),
        _ => language(info).name.to_owned(),
    }
}

/// One row of the language dropdown.
pub(super) struct LangChoice {
    pub id: String,
    pub name: String,
    pub detail: String,
    pub tag: String,
}

/// Dropdown rows for `query`: the whole registry plus the score
/// kinds, so a score block's language can be changed away and
/// back. Empty query keeps registry order with the score kinds
/// right after the diagram family; a query that names a score
/// kind (abc / tab / 工尺 / 乐谱…) puts it first.
pub(super) fn lang_choices(query: &str) -> Vec<LangChoice> {
    let score: [(&str, &str, &str); 3] = [
        ("abc", "ABC 乐谱", "abc · 乐谱"),
        ("tab", "吉他六线谱", "tab · guitar-tab · 乐谱"),
        ("gongche", "工尺谱", "gongche · 工尺 · 乐谱"),
    ];
    let mut rows: Vec<LangChoice> = search_languages(query)
        .into_iter()
        .map(|lang| {
            let mut parts = vec![lang.id.to_owned()];
            if !lang.aliases.is_empty() {
                parts.push(lang.aliases.join(" / "));
            }
            if !lang.extensions.is_empty() {
                parts.push(
                    lang.extensions
                        .iter()
                        .map(|e| format!(".{e}"))
                        .collect::<Vec<_>>()
                        .join(" "),
                );
            }
            LangChoice {
                id: lang.id.to_owned(),
                name: lang.name.to_owned(),
                detail: parts.join(" · "),
                tag: t(kind_tag(lang.kind)).to_owned(),
            }
        })
        .collect();
    let query = query.trim().to_ascii_lowercase();
    let matched: Vec<LangChoice> = score
        .iter()
        .filter(|(id, name, detail)| {
            query.is_empty()
                || id.contains(&query)
                || name.contains(&query)
                || detail.contains(&query)
        })
        .map(|(id, name, detail)| LangChoice {
            id: (*id).to_owned(),
            name: t(name).to_owned(),
            detail: (*detail).to_owned(),
            tag: t("乐谱").to_owned(),
        })
        .collect();
    if query.is_empty() {
        let at = rows
            .iter()
            .position(|row| row.id == "graphviz")
            .map_or(rows.len(), |index| index + 1);
        for (offset, row) in matched.into_iter().enumerate() {
            rows.insert(at + offset, row);
        }
    } else {
        // A named score kind leads; other matches trail.
        let (lead, rest): (Vec<_>, Vec<_>) = matched
            .into_iter()
            .partition(|row| row.id == query || row.name.contains(&query));
        let mut out = lead;
        out.extend(rows);
        out.extend(rest);
        rows = out;
    }
    rows
}

/// Whether editing this fence shows a rendered result under the
/// textarea (diagram/mindmap/mermaid). PlantUML and friends are
/// Diagram-kind in the registry but have no native renderer —
/// they used to duplicate the highlighted source below the box.
pub(super) fn has_live_render(info: &str) -> bool {
    let lang = language(info);
    lang.id == "mermaid" || diagram_for(lang, "").is_some()
}

impl EditorView {
    // ---- Language picker ----

    /// Left pill: toggle the language dropdown for `block`.
    /// Opening focuses the search box (type to fuzzy-search all
    /// languages); closing runs the paired exit.
    pub(super) fn code_lang_toggle(
        &mut self,
        block: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .code_ui
            .picker
            .as_ref()
            .is_some_and(|p| p.block == block && !p.closing)
        {
            self.code_lang_close(Some(window), cx);
            return;
        }
        let seq = self.code_ui.next_seq();
        // Reopening during an exit (same or another block)
        // replaces it instantly: the exit is interrupted, never
        // queued behind the entrance.
        self.code_ui.picker = Some(LangPicker {
            block,
            selected: 0,
            closing: false,
            seq,
            scroll: gpui::ScrollHandle::new(),
        });
        let search = self.code_lang_search.clone();
        search.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    /// Close the picker and hand focus back to the block being
    /// edited. The search box owned focus while open; without
    /// this, Esc / toggle-close / pick left focus on an
    /// unmounted input and typing went nowhere.
    pub(super) fn code_lang_close(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let Some(picker) = &mut self.code_ui.picker else {
            return;
        };
        if picker.closing {
            return;
        }
        picker.closing = true;
        let seq = picker.seq;
        if let Some(window) = window
            && self.tab().preview_editing.is_some()
        {
            let editor = self.block_editor.clone();
            editor.update(cx, |editor, cx| editor.focus(window, cx));
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(design::duration::EXIT))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this
                    .code_ui
                    .picker
                    .as_ref()
                    .is_some_and(|p| p.seq == seq && p.closing)
                {
                    this.code_ui.picker = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Pick a language for the block: rewrite the fence info
    /// string, keep the body, close with the exit animation.
    pub(super) fn code_lang_pick(
        &mut self,
        block: usize,
        language_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(current) = self.tab().session.blocks().get(block).cloned() else {
            self.code_lang_close(Some(window), cx);
            return;
        };
        if let Some(next) = set_fence_language(current.text.trim_end(), &language_id) {
            self.replace_block(block, &next, window, cx);
            // If this block is being edited, the markup model
            // still holds the OLD language: the next keystroke
            // rebuilt the source from it and silently reverted
            // the pick. Resync markup + highlighter + editor
            // value (body may lose trailing blank lines in the
            // rewrite), keeping the caret.
            if self.tab().preview_editing == Some(block) {
                let markup = super::wysiwyg::HiddenMarkup::parse(&next);
                let display = markup.display().to_owned();
                self.preview_markup = Some(markup);
                self.code_completion_close(cx);
                let editor = self.block_editor.clone();
                let selection = editor.read(cx).selected_range();
                let lang_id = language(&language_id).id.to_owned();
                editor.update(cx, |editor, cx| {
                    if editor.value().as_ref() != display.as_str() {
                        editor.set_value(display.clone(), window, cx);
                    }
                    let end = display.len();
                    editor.set_selected_range(selection.start.min(end)..selection.end.min(end), cx);
                    editor.set_highlighter(&lang_id, cx);
                });
            }
            self.report(
                tf(
                    "代码块语言已改为 {name}",
                    &[("name", fence_lang_name(&language_id))],
                ),
                cx,
            );
        }
        self.code_lang_close(Some(window), cx);
    }

    fn code_lang_move(&mut self, delta: i32, cx: &mut Context<Self>) {
        let query = self.code_lang_search.read(cx).value().to_string();
        let count = lang_choices(&query).len();
        if count == 0 {
            return;
        }
        if let Some(picker) = &mut self.code_ui.picker {
            let next = (picker.selected as i32 + delta).clamp(0, count as i32 - 1);
            picker.selected = next as usize;
            picker.scroll.scroll_to_item(picker.selected);
            cx.notify();
        }
    }

    fn code_lang_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.code_ui.picker.clone() else {
            return;
        };
        let query = self.code_lang_search.read(cx).value().to_string();
        let results = lang_choices(&query);
        if let Some(lang) = results.get(picker.selected.min(results.len().saturating_sub(1))) {
            let id = lang.id.clone();
            self.dispatch(Command::CodeLangPick(picker.block, id), window, cx);
        }
    }

    // ---- Copy actions ----

    fn code_block_body(&self, block: usize) -> Option<FencedCode> {
        let current = self.tab().session.blocks().get(block)?;
        parse_fence(current.text.trim_end())
    }

    pub(super) fn code_copy(&mut self, block: usize, cx: &mut Context<Self>) {
        let Some(parsed) = self.code_block_body(block) else {
            self.report(t("这一段不是代码块"), cx);
            return;
        };
        self.record_clipboard(&parsed.body, cx);
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(parsed.body));
        self.report(t("代码已复制"), cx);
    }

    /// Copy as a transparent-background PNG: render the
    /// highlighted code to RGBA, encode PNG, and put the image
    /// on the clipboard (GPUI image clipboard item; on Windows
    /// that lands as a bitmap/PNG other apps can paste). The
    /// save-to-file path stays available as the honest
    /// fallback (right pill second half is copy; saving is in
    /// the report hint / tool search command).
    pub(super) fn code_copy_png(&mut self, block: usize, cx: &mut Context<Self>) {
        let Some(parsed) = self.code_block_body(block) else {
            self.report(t("这一段不是代码块"), cx);
            return;
        };
        let theme = cx.theme().clone();
        match render_code_png(&parsed, &theme) {
            Ok(png) => {
                let image = gpui::Image {
                    format: gpui::ImageFormat::Png,
                    bytes: png,
                    id: 0,
                };
                cx.write_to_clipboard(gpui::ClipboardItem::new_image(&image));
                self.report(
                    t("透明底 PNG 已复制，可直接粘贴到文档/聊天；粘贴不了时用工具搜索「保存代码块 PNG」存成文件"),
                    cx,
                );
            }
            Err(message) => self.report(message, cx),
        }
    }

    /// Save the transparent PNG to a file (fallback when a
    /// target app will not take a clipboard image).
    pub(super) fn code_save_png(
        &mut self,
        block: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(parsed) = self.code_block_body(block) else {
            self.report(t("这一段不是代码块"), cx);
            return;
        };
        let theme = cx.theme().clone();
        let png = match render_code_png(&parsed, &theme) {
            Ok(png) => png,
            Err(message) => {
                self.report(message, cx);
                return;
            }
        };
        let directory = self
            .tab()
            .session
            .path()
            .and_then(|p| p.parent().map(Path::to_owned))
            .or_else(|| self.vault.clone())
            .unwrap_or_else(|| PathBuf::from("."));
        let chosen = cx.prompt_for_new_path(&directory, Some("code-block.png"));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else {
                return;
            };
            let result = std::fs::write(&path, &png);
            let _ = this.update_in(cx, |this, _window, cx| match result {
                Ok(()) => this.report(
                    tf(
                        "透明底 PNG 已保存到 {path}",
                        &[("path", path.display().to_string())],
                    ),
                    cx,
                ),
                Err(error) => this.report(
                    tf("保存 PNG 失败：{error}", &[("error", error.to_string())]),
                    cx,
                ),
            });
        })
        .detach();
    }

    // ---- Completion ----

    /// Refresh completion from the preview focus paragraph.
    /// Called on every block-editor change; only fires inside a
    /// fenced code block.
    pub(super) fn update_code_completion_preview(&mut self, cx: &mut Context<Self>) {
        if !self.preview_edit_owned() {
            self.code_completion_close(cx);
            return;
        }
        self.capture_caret_cache(cx);
        // IME composition: the prefix is pinyin, not code, and
        // Enter/number keys belong to the candidate window.
        if self.block_editor.read(cx).is_composing() {
            self.code_completion_close(cx);
            return;
        }
        if !self.feature("code_blocks", cx) {
            self.code_completion_close(cx);
            return;
        }
        // The preview focus editor holds DISPLAY text (fences
        // hidden, body only) — parsing it as fenced source
        // never matched, so completion never fired in preview
        // (user bug). Language comes from the hidden source in
        // the markup model; body/cursor are display coords.
        let value = self.block_editor.read(cx).value().to_string();
        let cursor = self.block_editor.read(cx).selected_range().end;
        let Some(parsed) = self
            .preview_markup
            .as_ref()
            .and_then(|markup| parse_fence(markup.source().trim_end()))
        else {
            self.code_completion_close(cx);
            return;
        };
        if cursor > parsed.body.len() && value.len() > parsed.body.len() {
            // Caret in trailing prose after the fence.
            self.code_completion_close(cx);
            return;
        }
        self.refresh_completion(
            CompletionSurface::PreviewBlock,
            &parsed.info,
            &value,
            0,
            cursor,
            false,
            cx,
        );
    }

    /// Refresh completion from the source editor (caret inside
    /// a fence in the whole document).
    pub(super) fn update_code_completion_source(&mut self, cx: &mut Context<Self>) {
        self.capture_caret_cache(cx);
        if self.tab().editor.read(cx).is_composing() {
            self.code_completion_close(cx);
            return;
        }
        if !self.feature("code_blocks", cx) {
            self.code_completion_close(cx);
            return;
        }
        // The preview focus paragraph owns completion while it
        // is being edited; do not fight it from the source side.
        if self.tab().preview_editing.is_some() {
            return;
        }
        let editor = self.tab().editor.clone();
        let text = editor.read(cx).value().to_string();
        let cursor = editor.read(cx).selected_range().end;
        let Some((info, body, range)) = fence_at(&text, cursor) else {
            self.code_completion_close(cx);
            return;
        };
        self.refresh_completion(
            CompletionSurface::Source,
            &info,
            &body,
            range.start,
            cursor,
            false,
            cx,
        );
    }

    /// Ctrl+Space: force completion open at the caret.
    pub(super) fn code_completion_force(&mut self, cx: &mut Context<Self>) {
        self.capture_caret_cache(cx);
        if self.preview_edit_owned() {
            let value = self.block_editor.read(cx).value().to_string();
            let cursor = self.block_editor.read(cx).selected_range().end;
            if let Some(parsed) = self
                .preview_markup
                .as_ref()
                .and_then(|markup| parse_fence(markup.source().trim_end()))
            {
                self.refresh_completion(
                    CompletionSurface::PreviewBlock,
                    &parsed.info,
                    &value,
                    0,
                    cursor,
                    true,
                    cx,
                );
            }
        } else {
            let editor = self.tab().editor.clone();
            let text = editor.read(cx).value().to_string();
            let cursor = editor.read(cx).selected_range().end;
            if let Some((info, body, range)) = fence_at(&text, cursor) {
                self.refresh_completion(
                    CompletionSurface::Source,
                    &info,
                    &body,
                    range.start,
                    cursor,
                    true,
                    cx,
                );
            }
        }
    }

    /// `body` is the current code block only (defined
    /// identifiers never leak in from other blocks);
    /// `body_offset` maps body offsets back to the edited
    /// text for applying the pick.
    #[allow(clippy::too_many_arguments)]
    fn refresh_completion(
        &mut self,
        source: CompletionSurface,
        info: &str,
        body: &str,
        body_offset: usize,
        cursor: usize,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        let lang = language(info);
        let body_cursor = cursor.saturating_sub(body_offset).min(body.len());
        let (body_prefix_start, prefix) = completion_prefix(body, body_cursor);
        let prefix_start = body_offset + body_prefix_start;
        if self.code_ui.dismissed_prefix.as_deref() == Some(prefix.as_str()) && !force {
            return;
        }
        self.code_ui.dismissed_prefix = None;
        // Auto-open needs a real prefix; Ctrl+Space opens with
        // whatever is there (even empty, listing snippets first
        // by score).
        if !force && prefix.chars().count() < 2 {
            self.code_completion_close(cx);
            return;
        }
        let items = completions(lang, body, &prefix, body_cursor, 10);
        if items.is_empty() {
            self.code_completion_close(cx);
            return;
        }
        match &mut self.code_ui.completion {
            // Same session: update in place, no entrance replay
            // per keystroke; a closing list reopens in place
            // (interruptible exit).
            Some(current) if current.source == source => {
                current.lang_id = lang.id.to_owned();
                current.prefix_start = prefix_start;
                current.cursor = cursor;
                current.prefix = prefix;
                current.items = items;
                current.selected = 0;
                current.closing = false;
            }
            _ => {
                let seq = self.code_ui.next_seq();
                self.code_ui.completion = Some(CodeCompletion {
                    source,
                    lang_id: lang.id.to_owned(),
                    prefix_start,
                    cursor,
                    prefix,
                    items,
                    selected: 0,
                    closing: false,
                    seq,
                });
            }
        }
        cx.notify();
    }

    /// Esc: close and stay closed at this prefix (the next
    /// keystroke used to reopen the list immediately).
    pub(super) fn code_completion_dismiss(&mut self, cx: &mut Context<Self>) {
        if let Some(current) = &self.code_ui.completion {
            self.code_ui.dismissed_prefix = Some(current.prefix.clone());
        }
        self.code_completion_close(cx);
    }

    pub(super) fn code_completion_close(&mut self, cx: &mut Context<Self>) {
        let Some(current) = &mut self.code_ui.completion else {
            return;
        };
        if current.closing {
            return;
        }
        current.closing = true;
        let seq = current.seq;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(design::duration::EXIT))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this
                    .code_ui
                    .completion
                    .as_ref()
                    .is_some_and(|c| c.seq == seq && c.closing)
                {
                    this.code_ui.completion = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn code_completion_move(&mut self, delta: i32, cx: &mut Context<Self>) {
        if let Some(current) = &mut self.code_ui.completion
            && !current.items.is_empty()
        {
            let count = current.items.len() as i32;
            current.selected = (current.selected as i32 + delta).rem_euclid(count) as usize;
            cx.notify();
        }
    }

    pub(super) fn code_completion_pick(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(current) = &self.code_ui.completion else {
            return;
        };
        let Some(item) = current.items.get(index).cloned() else {
            return;
        };
        let (source, prefix_start, cursor) = (current.source, current.prefix_start, current.cursor);
        // Close first (exit animation) so the edit's change
        // event does not immediately reopen over the result;
        // typing again reopens fresh.
        self.code_completion_close(cx);
        match source {
            CompletionSurface::PreviewBlock => {
                let editor = self.block_editor.clone();
                let value = editor.read(cx).value().to_string();
                let (next, caret) = apply_completion(&value, prefix_start, cursor, &item.insert);
                editor.update(cx, |editor, cx| {
                    editor.set_value(next, window, cx);
                    editor.set_selected_range(caret..caret, cx);
                    editor.focus(window, cx);
                });
            }
            CompletionSurface::Source => {
                let editor = self.tab().editor.clone();
                let value = editor.read(cx).value().to_string();
                let (next, caret) = apply_completion(&value, prefix_start, cursor, &item.insert);
                editor.update(cx, |editor, cx| {
                    editor.set_value(next, window, cx);
                    editor.set_selected_range(caret..caret, cx);
                    editor.focus(window, cx);
                });
            }
        }
        // The set_value change event may have refreshed the list
        // from the pre-pick caret; close again and suppress
        // reopening at the prefix the pick landed on.
        let (value, caret) = match source {
            CompletionSurface::PreviewBlock => (
                self.block_editor.read(cx).value().to_string(),
                self.block_editor.read(cx).selected_range().end,
            ),
            CompletionSurface::Source => {
                let editor = self.tab().editor.clone();
                (
                    editor.read(cx).value().to_string(),
                    editor.read(cx).selected_range().end,
                )
            }
        };
        let (_, landed_prefix) = completion_prefix(&value, caret);
        self.code_ui.dismissed_prefix = Some(landed_prefix);
        self.code_completion_close(cx);
        cx.notify();
    }

    /// After inserting a code/diagram/score template in the
    /// preview, select its body so the first keystroke replaces
    /// the template (the template selection the insert computed
    /// was collapsed to a caret at its start, so typing
    /// prepended garbage to the flowchart/score). Empty code
    /// blocks just keep the caret inside.
    pub(super) fn select_inserted_block_body(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.tab().preview_editing else {
            return;
        };
        let Some(block) = self.tab().session.blocks().get(index).cloned() else {
            return;
        };
        if parse_fence(block.text.trim_end()).is_none() {
            return;
        }
        let editor = self.block_editor.clone();
        let end = editor.read(cx).value().len();
        editor.update(cx, |editor, cx| {
            editor.set_selected_range(0..end, cx);
            editor.focus(window, cx);
        });
        cx.notify();
    }

    /// Key handling for the two dropdowns. NOTE: GPUI dispatches
    /// key *bindings* (the input's Enter/MoveUp/MoveDown/
    /// IndentInline actions) BEFORE key-down listeners, capture
    /// or bubble — a capture_key_down listener alone never sees
    /// those keys while an input is focused (that was the
    /// "completion list shows but Enter makes a newline, arrows
    /// move the caret" bug). The root therefore also intercepts
    /// those four actions in the capture phase and routes them
    /// here; this function stays the single decision point.
    /// Typing keys are never consumed, so search/completion
    /// filtering keeps working.
    pub(super) fn code_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        // Ctrl+Space forces completion inside a code block.
        if modifiers.control && key == "space" && self.feature("code_blocks", cx) {
            self.code_completion_force(cx);
            return self.code_ui.completion.is_some();
        }
        if modifiers.control || modifiers.alt || modifiers.platform {
            return false;
        }
        // Language picker first (it owns the search input focus).
        if self.code_ui.picker.as_ref().is_some_and(|p| !p.closing) {
            match key {
                "down" => {
                    self.code_lang_move(1, cx);
                    return true;
                }
                "up" => {
                    self.code_lang_move(-1, cx);
                    return true;
                }
                "enter" | "tab" => {
                    self.code_lang_confirm(window, cx);
                    return true;
                }
                "escape" => {
                    self.dispatch(Command::CodeLangClose, window, cx);
                    return true;
                }
                _ => return false,
            }
        }
        if self.code_ui.completion.as_ref().is_some_and(|c| !c.closing) {
            match key {
                "down" => {
                    self.code_completion_move(1, cx);
                    return true;
                }
                "up" => {
                    self.code_completion_move(-1, cx);
                    return true;
                }
                "enter" | "tab" => {
                    let selected = self
                        .code_ui
                        .completion
                        .as_ref()
                        .map(|c| c.selected)
                        .unwrap_or(0);
                    self.dispatch(Command::CodeCompletePick(selected), window, cx);
                    return true;
                }
                "escape" => {
                    self.dispatch(Command::CodeCompleteClose, window, cx);
                    return true;
                }
                // Caret moves away: dismiss (animated) and let
                // the key through to the editor.
                "left" | "right" | "home" | "end" | "pageup" | "pagedown" => {
                    self.code_completion_close(cx);
                    return false;
                }
                _ => return false,
            }
        }
        false
    }
}

// ---- Rendering ----

/// Token colour from the current theme (adapts to light/dark
/// and custom themes; no hard-coded palette).
fn token_color(kind: TokenKind, theme: &Theme) -> Hsla {
    match kind {
        TokenKind::Plain => theme.foreground,
        TokenKind::Keyword => theme.primary,
        TokenKind::Type => theme.info,
        TokenKind::Function => theme.link,
        TokenKind::String => theme.success,
        TokenKind::Comment => theme.muted_foreground,
        TokenKind::Number => theme.warning,
        TokenKind::Operator => theme.accent_foreground.opacity(0.85),
        TokenKind::Punctuation => theme.muted_foreground,
        TokenKind::Meta => theme.danger.opacity(0.9),
    }
}

fn kind_tag(kind: CodeKind) -> &'static str {
    match kind {
        CodeKind::Code => "代码",
        CodeKind::Diagram => "流程图",
        CodeKind::Mindmap => "思维导图",
        CodeKind::Plain => "纯文本",
    }
}

pub(super) fn problem_text_pub(problem: CodeProblem) -> String {
    match problem {
        CodeProblem::UnclosedBracket(open) => tf(
            "括号 {open} 没有配对的右括号",
            &[("open", open.to_string())],
        ),
        CodeProblem::UnmatchedBracket(close) => tf(
            "多余的右括号 {close}，没有对应的左括号",
            &[("close", close.to_string())],
        ),
        CodeProblem::MismatchedBracket { open, close } => tf(
            "括号不配对：{open} 对上了 {close}",
            &[("open", open.to_string()), ("close", close.to_string())],
        ),
        CodeProblem::UnclosedString => t("字符串引号没有闭合").to_owned(),
        CodeProblem::UnclosedComment => t("块注释没有闭合").to_owned(),
        CodeProblem::UnclosedFence => t("代码块缺少结尾的围栏（```）").to_owned(),
        CodeProblem::DiagramLine => t("这一行图语法有问题，已跳过").to_owned(),
        CodeProblem::MindmapIndent => t("思维导图缩进跳级了（每级缩进 2 个空格）").to_owned(),
        CodeProblem::GraphvizShape => {
            t("Graphviz 应以 digraph { … } 或 graph { … } 包裹").to_owned()
        }
    }
}

/// Highlighted code body: line-number gutter + token spans per
/// line, on a theme-tinted surface (background follows the
/// current theme; no gradient).
fn highlighted_code(parsed: &FencedCode, theme: &Theme) -> gpui::AnyElement {
    let lang = language(&parsed.info);
    let tokens = tokenize(lang, &parsed.body);
    // Split tokens into lines, keeping token kinds.
    let mut lines: Vec<Vec<(TokenKind, String)>> = vec![Vec::new()];
    for token in tokens {
        let mut parts = token.text.split('\n').peekable();
        while let Some(part) = parts.next() {
            if !part.is_empty() {
                lines
                    .last_mut()
                    .unwrap()
                    .push((token.kind, part.to_owned()));
            }
            if parts.peek().is_some() {
                lines.push(Vec::new());
            }
        }
    }
    if lines.is_empty() {
        lines.push(Vec::new());
    }
    let gutter_w = 34.;
    let mut body = v_flex().gap_0().py_2();
    for (index, line) in lines.into_iter().enumerate() {
        let mut row = h_flex().items_start().gap_0();
        row = row.child(
            div()
                .flex_none()
                .w(px(gutter_w))
                .pr_2()
                .text_right()
                .text_xs()
                .text_color(theme.muted_foreground.opacity(0.65))
                .font_family(theme.mono_font_family.clone())
                .child(format!("{}", index + 1)),
        );
        let mut code_line = h_flex().flex_1().min_w_0().flex_wrap().gap_0();
        if line.is_empty() {
            code_line = code_line.child(div().child(" "));
        }
        for (kind, text) in line {
            code_line = code_line.child(
                div()
                    .text_sm()
                    .font_family(theme.mono_font_family.clone())
                    .text_color(token_color(kind, theme))
                    .when(kind == TokenKind::Keyword, |this| {
                        this.font_weight(gpui::FontWeight::SEMIBOLD)
                    })
                    .child(text),
            );
        }
        body = body.child(row.child(code_line));
    }
    div()
        .rounded(px(design::radius::CARD))
        .border_1()
        .border_color(theme.border.opacity(design::hairline::ROW))
        .bg(theme.muted.opacity(0.45))
        .px_2()
        .overflow_x_hidden()
        .child(body)
        .into_any_element()
}

fn stroke(
    window: &mut gpui::Window,
    from: Point<Pixels>,
    to: Point<Pixels>,
    width: f32,
    color: Hsla,
) {
    let mut builder = PathBuilder::stroke(px(width));
    builder.move_to(from);
    builder.line_to(to);
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

fn arrow(window: &mut gpui::Window, tip: Point<Pixels>, from: Point<Pixels>, color: Hsla) {
    let dx = tip.x.as_f32() - from.x.as_f32();
    let dy = tip.y.as_f32() - from.y.as_f32();
    let len = (dx * dx + dy * dy).sqrt().max(1.);
    let (ux, uy) = (dx / len, dy / len);
    let (qx, qy) = (-uy, ux);
    let bx = tip.x.as_f32() - ux * 9.;
    let by = tip.y.as_f32() - uy * 9.;
    let mut builder = PathBuilder::fill();
    builder.add_polygon(
        &[
            tip,
            point(px(bx + qx * 4.), px(by + qy * 4.)),
            point(px(bx - qx * 4.), px(by - qy * 4.)),
        ],
        true,
    );
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

/// Native diagram drawing (mind map tree / Graphviz layered
/// graph): theme-coloured node boxes + canvas edges on a
/// theme surface. Layout: BFS depth gives layers; mind maps
/// grow left-to-right by depth, Graphviz follows rankdir.
fn diagram_element(diagram: &Diagram, theme: &Theme, empty_hint: &str) -> gpui::AnyElement {
    if diagram.nodes.is_empty() {
        return div()
            .rounded(px(design::radius::CARD))
            .border_1()
            .border_color(theme.border.opacity(design::hairline::ROW))
            .bg(theme.muted.opacity(0.45))
            .p_3()
            .text_sm()
            .text_color(theme.muted_foreground)
            .child(empty_hint.to_owned())
            .into_any_element();
    }
    // Layer per node: mind-map depth, else BFS from roots.
    let mut depth: Vec<usize> = diagram.nodes.iter().map(|n| n.depth).collect();
    if diagram.nodes.iter().all(|n| n.depth == 0) {
        for _ in 0..diagram.nodes.len() {
            let mut changed = false;
            for edge in &diagram.edges {
                if depth[edge.to] < depth[edge.from] + 1 && depth[edge.from] < diagram.nodes.len() {
                    depth[edge.to] = depth[edge.from] + 1;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }
    let layers = depth.iter().max().copied().unwrap_or(0) + 1;
    let mut per_layer: Vec<Vec<usize>> = vec![Vec::new(); layers];
    for (i, d) in depth.iter().enumerate() {
        per_layer[*d].push(i);
    }
    let widest = per_layer.iter().map(Vec::len).max().unwrap_or(1);
    let node_w = 148f32;
    let node_h = 40f32;
    let gap_along = 44f32;
    let gap_across = 22f32;
    let horizontal = diagram.horizontal;
    let (width, height) = if horizontal {
        (
            layers as f32 * (node_w + gap_along) + gap_along,
            widest as f32 * (node_h + gap_across) + gap_across,
        )
    } else {
        (
            widest as f32 * (node_w + gap_across) + gap_across,
            layers as f32 * (node_h + gap_along) + gap_along,
        )
    };
    let mut centres: Vec<(f32, f32)> = vec![(0., 0.); diagram.nodes.len()];
    for (layer, nodes) in per_layer.iter().enumerate() {
        for (slot, &node) in nodes.iter().enumerate() {
            let spread = if horizontal { height } else { width };
            let step = spread / (nodes.len() + 1) as f32;
            let across = step * (slot + 1) as f32;
            let along = gap_along
                + layer as f32 * ((if horizontal { node_w } else { node_h }) + gap_along)
                + (if horizontal { node_w } else { node_h }) / 2.;
            centres[node] = if horizontal {
                (along, across)
            } else {
                (across, along)
            };
        }
    }
    type EdgeLine = ((f32, f32), (f32, f32), Option<String>);
    let edges: Vec<EdgeLine> = diagram
        .edges
        .iter()
        .map(|e| (centres[e.from], centres[e.to], e.label.clone()))
        .collect();
    let line_color = theme.muted_foreground.opacity(0.85);
    let canvas_edges = edges.clone();
    let mut root = div()
        .relative()
        .w(px(width))
        .h(px(height))
        .max_w_full()
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let origin = bounds.origin;
                    for ((fx, fy), (tx, ty), _) in &canvas_edges {
                        let from = point(origin.x + px(*fx), origin.y + px(*fy));
                        let to = point(origin.x + px(*tx), origin.y + px(*ty));
                        // Elbow connector for mind maps reads
                        // like a tree; straight arrow otherwise.
                        stroke(window, from, to, 1.6, line_color);
                        arrow(window, to, from, line_color);
                    }
                },
            )
            .absolute()
            .inset_0(),
        );
    for ((fx, fy), (tx, ty), label) in &edges {
        if let Some(label) = label {
            root = root.child(
                div()
                    .absolute()
                    .left(px((fx + tx) / 2. - 40.))
                    .top(px((fy + ty) / 2. - 9.))
                    .w(px(80.))
                    .text_center()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .bg(theme.background.opacity(0.85))
                    .child(label.clone()),
            );
        }
    }
    for (i, node) in diagram.nodes.iter().enumerate() {
        let (cx, cy) = centres[i];
        let root_node = depth[i] == 0;
        root = root.child(
            div()
                .absolute()
                .left(px(cx - node_w / 2.))
                .top(px(cy - node_h / 2.))
                .w(px(node_w))
                .h(px(node_h))
                .rounded(px(design::radius::CARD))
                .border_1()
                .border_color(theme.primary.opacity(if root_node { 0.8 } else { 0.5 }))
                .bg(if root_node {
                    theme.primary.opacity(0.14)
                } else {
                    theme.popover
                })
                .shadow_sm()
                .flex()
                .items_center()
                .justify_center()
                .px_2()
                .text_sm()
                .text_color(theme.foreground)
                .when(root_node, |this| {
                    this.font_weight(gpui::FontWeight::SEMIBOLD)
                })
                .child(node.label.clone()),
        );
    }
    div()
        .rounded(px(design::radius::CARD))
        .border_1()
        .border_color(theme.border.opacity(design::hairline::ROW))
        .bg(theme.muted.opacity(0.35))
        .flex()
        .justify_center()
        .py_2()
        .overflow_x_hidden()
        .child(root)
        .into_any_element()
}

/// One pill half / pill button. Press feedback is an opacity
/// dip (120ms tier is the component's own active state);
/// hover lifts the surface one step. Clicks never fall
/// through to the paragraph's click-to-edit.
fn pill_button(
    id: (&'static str, usize),
    label: String,
    theme: &Theme,
    weak: WeakEntity<EditorView>,
    command: Command,
) -> gpui::AnyElement {
    let hover = theme.muted.opacity(0.9);
    div()
        .id(id)
        .px_3()
        .h(px(26.))
        .flex()
        .items_center()
        .gap_1()
        .text_xs()
        .text_color(theme.foreground)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .active(|style| style.opacity(0.75))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            if let Some(view) = weak.upgrade() {
                view.update(cx, |this, cx| this.dispatch(command.clone(), window, cx));
            }
        })
        .child(label)
        .into_any_element()
}

/// The language dropdown: search box + full scrollable list
/// (every supported language, fuzzy-filtered, never truncated,
/// height-capped so it cannot run off the page).
#[allow(clippy::too_many_arguments)]
fn language_dropdown(
    motion: MotionCtx,
    picker: &LangPicker,
    query: &str,
    current_id: &str,
    search_input: Entity<InputState>,
    weak: WeakEntity<EditorView>,
    theme: &Theme,
) -> gpui::AnyElement {
    let results = lang_choices(query);
    let total = lang_choices("").len();
    let mut list = v_flex()
        .id(("code-lang-list", picker.block))
        .max_h(px(300.))
        .overflow_y_scroll()
        .track_scroll(&picker.scroll)
        .gap_0()
        .p_1();
    if results.is_empty() {
        list = list.child(
            div()
                .px_2()
                .py_2()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(t("没有匹配的语言，换个关键词试试")),
        );
    }
    for (index, lang) in results.iter().enumerate() {
        let selected = index == picker.selected;
        let is_current = lang.id == current_id
            || (lang.id == "tab" && matches!(current_id, "guitar-tab" | "guitartab" | "guitar"))
            || (lang.id == "gongche" && matches!(current_id, "gong-chi" | "工尺谱" | "工尺"));
        let weak = weak.clone();
        let block = picker.block;
        let lang_id = lang.id.clone();
        let detail = lang.detail.clone();
        list = list.child(
            h_flex()
                .id(("code-lang-row", index))
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded(px(design::radius::ROW))
                .cursor_pointer()
                .when(selected, |this| this.bg(theme.accent.opacity(0.55)))
                .hover(|style| style.bg(theme.muted.opacity(0.8)))
                .active(|style| style.opacity(0.8))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    if let Some(view) = weak.upgrade() {
                        view.update(cx, |this, cx| {
                            this.dispatch(
                                Command::CodeLangPick(block, lang_id.clone()),
                                window,
                                cx,
                            );
                        });
                    }
                })
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0()
                        .child(
                            h_flex()
                                .gap_1()
                                .items_center()
                                .child(div().text_sm().child(lang.name.clone()))
                                .when(is_current, |this| {
                                    this.child(
                                        div().text_xs().text_color(theme.primary).child(t("当前")),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(detail),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .px_2()
                        .py_0p5()
                        .rounded_full()
                        .bg(theme.muted.opacity(0.7))
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(lang.tag.clone()),
                ),
        );
    }
    let panel = v_flex()
        .id(("code-lang-dropdown", picker.block))
        .w(px(320.))
        .max_w_full()
        .gap_1()
        .p_2()
        .rounded(px(design::radius::PANEL))
        .border_1()
        .border_color(theme.border.opacity(design::hairline::SHELL))
        .bg(theme.popover)
        .text_color(theme.popover_foreground)
        .shadow_md()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(Input::new(&search_input).cleanable(true).small())
        .child(list)
        .child(
            div()
                .px_1()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(tf(
                    "共 {total} 种语言/功能 · ↑↓ 选择 · Enter 确认 · Esc 关闭",
                    &[("total", total.to_string())],
                )),
        );
    // Deferred so the dropdown paints above following blocks;
    // anchored under the left pill, dropping from it.
    deferred(
        div()
            .absolute()
            .left(px(0.))
            .top(px(32.))
            .child(paired_motion(
                motion,
                "code-lang-menu",
                picker.seq,
                picker.closing,
                dropdown_pose,
                panel,
            )),
    )
    .into_any_element()
}

/// A whole fenced code block in the preview: pill bar on top,
/// highlighted code / diagram below, diagnostics last. The
/// picker dropdown (when open for this block) hangs from the
/// left pill.
#[allow(clippy::too_many_arguments)]
/// Pill bar shared by the rendered block and the in-place
/// editing block (Typora-style: the bar stays while typing).
pub(super) fn code_pill_bar(
    motion: MotionCtx,
    parsed: &FencedCode,
    index: usize,
    picker: Option<&LangPicker>,
    search_query: &str,
    search_input: Entity<InputState>,
    weak: WeakEntity<EditorView>,
    theme: &Theme,
) -> gpui::AnyElement {
    // Left pill: current language, opens the picker.
    let left_pill = h_flex()
        .id(("code-lang-pill", index))
        .items_center()
        .rounded_full()
        .border_1()
        .border_color(theme.border.opacity(design::hairline::SHELL))
        .bg(theme.popover)
        .shadow_sm()
        .overflow_hidden()
        .child(pill_button(
            ("code-lang-open", index),
            format!("{} ▾", fence_lang_name(&parsed.info)),
            theme,
            weak.clone(),
            Command::CodeLangToggle(index),
        ));
    // Right pill, two halves: copy code / copy transparent PNG.
    let right_pill = h_flex()
        .items_center()
        .rounded_full()
        .border_1()
        .border_color(theme.border.opacity(design::hairline::SHELL))
        .bg(theme.popover)
        .shadow_sm()
        .overflow_hidden()
        .child(pill_button(
            ("code-copy", index),
            t("复制代码").to_owned(),
            theme,
            weak.clone(),
            Command::CodeCopy(index),
        ))
        .child(
            div()
                .w(px(1.))
                .h(px(16.))
                .bg(theme.border.opacity(design::hairline::DIVIDER)),
        )
        .child(pill_button(
            ("code-copy-png", index),
            t("复制为透明 PNG").to_owned(),
            theme,
            weak.clone(),
            Command::CodeCopyPng(index),
        ));
    let bar = h_flex()
        .items_center()
        .justify_between()
        .gap_2()
        .pb_1()
        .child(left_pill)
        .child(right_pill);
    let mut root = v_flex().relative().gap_0().child(bar);
    if picker.is_some_and(|p| p.block == index)
        && let Some(picker) = picker
    {
        root = root.child(language_dropdown(
            motion,
            picker,
            search_query,
            &parsed.info,
            search_input,
            weak,
            theme,
        ));
    }
    root.into_any_element()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn code_block_element(
    motion: MotionCtx,
    parsed: &FencedCode,
    index: usize,
    picker: Option<&LangPicker>,
    search_query: &str,
    search_input: Entity<InputState>,
    weak: WeakEntity<EditorView>,
    theme: &Theme,
) -> gpui::AnyElement {
    let bar = code_pill_bar(
        motion,
        parsed,
        index,
        picker,
        search_query,
        search_input,
        weak.clone(),
        theme,
    );
    let body = code_body_element(parsed, theme);
    let mut root = v_flex().relative().gap_0().child(bar).child(body);
    for problem in code_problems(parsed) {
        root = root.child(div().pt_1().text_xs().text_color(theme.danger).child(tf(
            "第 {line} 行：{problem}",
            &[
                ("line", problem.line.to_string()),
                ("problem", problem_text_pub(problem.problem)),
            ],
        )));
    }
    root.into_any_element()
}

/// Rendered body only (diagram/mindmap drawing or highlighted
/// code), reused under the in-place editor for live preview
/// while typing diagram/mindmap source.
pub(super) fn code_body_element(parsed: &FencedCode, theme: &Theme) -> gpui::AnyElement {
    let lang = language(&parsed.info);
    if lang.id == "mermaid" {
        super::markdown_preview::mermaid_with_diagnostics(&parsed.body, theme)
    } else if let Some(diagram) = diagram_for(lang, &parsed.body) {
        let hint = if lang.kind == CodeKind::Mindmap {
            t("思维导图为空：第一行写中心主题，分支每级缩进 2 个空格")
        } else {
            t("流程图为空：写 digraph { a -> b } 这样的定义后会渲染")
        };
        diagram_element(&diagram, theme, hint)
    } else {
        highlighted_code(parsed, theme)
    }
}

fn code_problems(parsed: &FencedCode) -> Vec<eirvan_document::code::CodeDiagnostic> {
    let lang = language(&parsed.info);
    let mut problems = if lang.id == "mermaid" {
        Vec::new()
    } else {
        diagnostics(lang, &parsed.body)
    };
    if !parsed.closed {
        problems.push(eirvan_document::code::CodeDiagnostic {
            line: parsed.body.lines().count().max(1),
            problem: CodeProblem::UnclosedFence,
        });
    }
    problems.into_iter().take(3).collect()
}

/// Place a caret-anchored popup (code/wiki completion) under
/// the caret, clamped into the viewport; flips above the
/// caret line when there is no room below. Pure so the
/// geometry is regression-tested without a window.
#[allow(clippy::too_many_arguments)]
pub(super) fn popup_position(
    caret_x: f32,
    caret_top: f32,
    caret_bottom: f32,
    panel_w: f32,
    panel_h: f32,
    viewport_w: f32,
    viewport_h: f32,
) -> (f32, f32) {
    let left = caret_x.clamp(8., (viewport_w - panel_w - 8.).max(8.));
    let below = caret_bottom + 4.;
    let top = if below + panel_h <= viewport_h - 8. {
        below
    } else {
        (caret_top - panel_h - 4.).max(8.)
    };
    (left, top)
}

/// Token highlight ranges for the in-place code editor.
/// `TextareaState::set_highlighter` is a no-op outside
/// CodeEditor mode (gpui-base), so the editing block painted
/// plain black; the focus paragraph instead overlays these
/// ranges on the textarea, same mechanism as inline styles.
pub(super) fn code_token_highlights(
    body: &str,
    info: &str,
    theme: &Theme,
) -> Vec<(std::ops::Range<usize>, gpui::HighlightStyle)> {
    let lang = language(info);
    let mut offset = 0usize;
    let mut ranges = Vec::new();
    for token in tokenize(lang, body) {
        let end = offset + token.text.len();
        if end > offset {
            ranges.push((
                offset..end,
                gpui::HighlightStyle {
                    color: Some(token_color(token.kind, theme)),
                    font_weight: (token.kind == TokenKind::Keyword)
                        .then_some(gpui::FontWeight::SEMIBOLD),
                    ..Default::default()
                },
            ));
        }
        offset = end;
    }
    ranges
}

impl EditorView {
    /// Completion dropdown overlay anchored under the caret
    /// (like the wiki completion): keyword / snippet / symbol candidates with
    /// the keyboard selection highlighted. Entrance rises,
    /// exit sinks back along the same path.
    pub(super) fn code_completion_overlay(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let current = self.code_ui.completion.as_ref()?;
        let theme = cx.theme().clone();
        // Compact panel (small text/rows, per real-machine
        // feedback), still clamped so a narrow window cannot
        // push it off-screen; height matches the actual row
        // height so the flip-above decision is honest.
        let width = 280_f32.min((self.viewport_w - 16.).max(220.));
        let height = 30. + current.items.len() as f32 * 24.;
        let (left, top) = self.caret_popup_anchor(width, height, cx);
        let mut panel = v_flex()
            .id("code-completion")
            .w(px(width))
            .gap_0()
            .p_1()
            .rounded(px(design::radius::PANEL))
            .border_1()
            .border_color(theme.border.opacity(design::hairline::SHELL))
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .shadow_md()
            .occlude()
            .child(
                div()
                    .px_1()
                    .pb_0p5()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(tf(
                        "{lang} 补全 · ↑↓ 选择 · Enter/Tab 插入 · Esc 关闭",
                        &[("lang", language(&current.lang_id).name.to_owned())],
                    )),
            );
        for (index, item) in current.items.iter().enumerate() {
            let selected = index == current.selected;
            // IDEA-style row: category icon chip + name +
            // source note + category label.
            let (icon, tag, tint) = match item.kind {
                CompletionKind::Keyword => {
                    (gpui_kit_assets::IconName::Code, t("关键词"), theme.primary)
                }
                CompletionKind::Snippet => {
                    (gpui_kit_assets::IconName::Puzzle, t("片段"), theme.warning)
                }
                CompletionKind::Type => (gpui_kit_assets::IconName::Layers, t("类型"), theme.info),
                CompletionKind::Variable => {
                    (gpui_kit_assets::IconName::Type, t("变量"), theme.link)
                }
                CompletionKind::Constant => (
                    gpui_kit_assets::IconName::LockKeyhole,
                    t("常量"),
                    theme.danger,
                ),
                CompletionKind::Function => (
                    gpui_kit_assets::IconName::SquareFunction,
                    t("函数"),
                    theme.success,
                ),
                CompletionKind::Method => (
                    gpui_kit_assets::IconName::Workflow,
                    t("方法"),
                    theme.success,
                ),
                CompletionKind::Class => (gpui_kit_assets::IconName::Package, t("类"), theme.info),
                CompletionKind::Field => (gpui_kit_assets::IconName::List, t("字段"), theme.link),
                CompletionKind::Parameter => (
                    gpui_kit_assets::IconName::Keyboard,
                    t("参数"),
                    theme.muted_foreground,
                ),
            };
            let detail = match item.source {
                CandidateSource::LanguageKeyword => tf(
                    "{lang} 关键词",
                    &[("lang", language(&current.lang_id).name.to_owned())],
                ),
                CandidateSource::BuiltinFunction => tf(
                    "{lang} 内置函数",
                    &[("lang", language(&current.lang_id).name.to_owned())],
                ),
                CandidateSource::BuiltinType => tf(
                    "{lang} 内置类型",
                    &[("lang", language(&current.lang_id).name.to_owned())],
                ),
                CandidateSource::Snippet => tf(
                    "{lang} 代码片段",
                    &[("lang", language(&current.lang_id).name.to_owned())],
                ),
                CandidateSource::DefinedInBlock { line } => {
                    tf("本块定义 · 第 {line} 行", &[("line", line.to_string())])
                }
            };
            panel = panel.child(
                h_flex()
                    .id(("code-complete-row", index))
                    .items_center()
                    .gap_1p5()
                    .px_1p5()
                    .py_0p5()
                    .rounded(px(design::radius::ROW))
                    .cursor_pointer()
                    .when(selected, |this| this.bg(theme.accent.opacity(0.55)))
                    .hover(|style| style.bg(theme.muted.opacity(0.8)))
                    .active(|style| style.opacity(0.8))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            window.prevent_default();
                            this.dispatch(Command::CodeCompletePick(index), window, cx);
                        }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .size(px(16.))
                            .rounded(px(design::radius::CONTROL))
                            .bg(tint.opacity(0.16))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(gpui_component::Icon::new(icon).xsmall().text_color(tint)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .font_family(theme.mono_font_family.clone())
                            .child(item.label.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(detail),
                    )
                    .child(
                        div()
                            .flex_none()
                            .px_1p5()
                            .rounded_full()
                            .bg(tint.opacity(0.16))
                            .text_xs()
                            .text_color(tint)
                            .child(tag),
                    ),
            );
        }
        Some(
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .child(paired_motion(
                    self.code_motion_ctx(cx),
                    "code-completion-menu",
                    current.seq,
                    current.closing,
                    completion_pose,
                    panel,
                ))
                .into_any_element(),
        )
    }
}

// ---- Transparent PNG rendering ----
//
// The code is rasterised with a tiny built-in 8x16 grayscale
// glyph atlas (ASCII, derived from DejaVu Sans Mono, a
// permissively licensed font) at 2x scale, token colours from
// the current theme, on a fully transparent background (zero
// gradient, zero fill). Non-ASCII characters (Chinese etc.)
// render as a hollow box — an honest limitation of the
// built-in atlas, stated in the guide; the clipboard/save
// paths themselves are complete.

const GLYPH_W: usize = 8;
const GLYPH_H: usize = 16;
const PNG_SCALE: usize = 2;
/// Alpha atlas for ASCII 32..=126, row-major per glyph.
static GLYPH_ATLAS: &[u8] = &[
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 56, 255, 68, 0, 0, 0, 0, 0, 56, 255, 68, 0, 0, 0, 0, 0, 56,
    255, 68, 0, 0, 0, 0, 0, 56, 255, 68, 0, 0, 0, 0, 0, 54, 255, 66, 0, 0, 0, 0, 0, 41, 255, 52, 0,
    0, 0, 0, 0, 24, 255, 36, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 56,
    255, 68, 0, 0, 0, 0, 0, 56, 255, 68, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 136, 192, 0, 184,
    144, 0, 0, 0, 136, 192, 0, 184, 144, 0, 0, 0, 136, 192, 0, 184, 144, 0, 0, 0, 136, 192, 0, 184,
    144, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 73, 226, 0, 81, 218, 0, 0, 0, 138, 161, 0, 146, 153, 0, 0, 0, 203, 96, 0,
    211, 88, 36, 255, 255, 255, 255, 255, 255, 255, 0, 0, 75, 224, 0, 87, 213, 0, 0, 0, 128, 171,
    0, 139, 161, 0, 0, 0, 181, 118, 0, 190, 109, 0, 252, 255, 255, 255, 255, 255, 255, 255, 0, 57,
    240, 2, 65, 234, 1, 0, 0, 122, 177, 0, 130, 169, 0, 0, 0, 187, 112, 0, 195, 104, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 168, 16, 0, 0, 0, 0, 0, 0, 168, 16, 0, 0, 0, 0, 92, 209, 252, 224,
    133, 14, 0, 68, 249, 72, 171, 44, 117, 101, 0, 141, 195, 0, 168, 16, 0, 0, 0, 121, 231, 16,
    168, 16, 0, 0, 0, 18, 215, 235, 231, 109, 26, 0, 0, 0, 7, 89, 214, 222, 246, 91, 0, 0, 0, 0,
    168, 16, 136, 246, 0, 0, 0, 0, 168, 16, 67, 255, 0, 131, 114, 38, 170, 37, 176, 197, 0, 23,
    136, 213, 253, 231, 159, 22, 0, 0, 0, 0, 168, 16, 0, 0, 0, 0, 0, 0, 168, 16, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 12, 170, 242, 187, 26, 0, 0, 0, 134, 164, 14, 127, 169, 0,
    0, 0, 185, 70, 0, 27, 223, 0, 0, 0, 136, 159, 13, 127, 173, 0, 0, 32, 14, 173, 243, 191, 34,
    85, 184, 188, 0, 0, 40, 140, 208, 133, 34, 0, 39, 190, 175, 76, 28, 188, 242, 169, 12, 24, 0,
    0, 166, 129, 14, 163, 0, 0, 0, 0, 217, 34, 0, 67, 0, 0, 0, 0, 169, 127, 13, 160, 0, 0, 0, 0,
    28, 191, 243, 175, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 103, 221, 252, 255, 104, 0, 0, 36, 255, 86,
    4, 0, 0, 0, 0, 45, 255, 35, 0, 0, 0, 0, 0, 0, 197, 175, 1, 0, 0, 0, 0, 77, 238, 243, 108, 0, 0,
    0, 25, 242, 79, 98, 246, 40, 0, 99, 113, 212, 0, 0, 177, 205, 5, 112, 142, 192, 0, 0, 23, 235,
    133, 161, 104, 241, 18, 0, 0, 82, 252, 243, 13, 222, 192, 43, 11, 87, 246, 227, 0, 29, 171,
    242, 239, 190, 82, 228, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 32, 255, 36, 0, 0, 0, 0, 0, 32, 255,
    36, 0, 0, 0, 0, 0, 32, 255, 36, 0, 0, 0, 0, 0, 32, 255, 36, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 15, 234, 57, 0,
    0, 0, 0, 0, 140, 182, 0, 0, 0, 0, 0, 14, 243, 79, 0, 0, 0, 0, 0, 99, 245, 5, 0, 0, 0, 0, 0,
    164, 192, 0, 0, 0, 0, 0, 0, 203, 158, 0, 0, 0, 0, 0, 0, 219, 144, 0, 0, 0, 0, 0, 0, 203, 158,
    0, 0, 0, 0, 0, 0, 164, 192, 0, 0, 0, 0, 0, 0, 99, 245, 5, 0, 0, 0, 0, 0, 14, 243, 79, 0, 0, 0,
    0, 0, 0, 140, 182, 0, 0, 0, 0, 0, 0, 15, 234, 57, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 50, 237, 19, 0, 0, 0, 0, 0, 0, 174, 147, 0, 0, 0, 0, 0, 0,
    72, 246, 16, 0, 0, 0, 0, 0, 3, 240, 103, 0, 0, 0, 0, 0, 0, 185, 170, 0, 0, 0, 0, 0, 0, 151,
    210, 0, 0, 0, 0, 0, 0, 137, 226, 0, 0, 0, 0, 0, 0, 151, 210, 0, 0, 0, 0, 0, 0, 185, 170, 0, 0,
    0, 0, 0, 3, 240, 103, 0, 0, 0, 0, 0, 74, 246, 17, 0, 0, 0, 0, 0, 176, 147, 0, 0, 0, 0, 0, 50,
    237, 19, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 216, 0, 0, 0, 0, 127, 130, 11, 216, 10, 126, 132, 0, 1, 82, 184, 241, 184, 86, 1, 0, 1,
    81, 184, 241, 184, 85, 1, 0, 127, 131, 11, 216, 10, 127, 133, 0, 0, 0, 0, 216, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 28, 255, 32, 0, 0, 0, 0, 0, 28, 255, 32, 0,
    0, 0, 0, 0, 28, 255, 32, 0, 0, 92, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 28, 255, 32, 0,
    0, 0, 0, 0, 28, 255, 32, 0, 0, 0, 0, 0, 28, 255, 32, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    84, 255, 132, 0, 0, 0, 0, 0, 96, 255, 106, 0, 0, 0, 0, 0, 162, 224, 7, 0, 0, 0, 0, 1, 231, 90,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 100, 255, 255, 255, 108, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 108, 255, 108, 0, 0, 0, 0, 0, 108, 255, 108, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 186, 169, 0, 0, 0, 0, 0, 53, 254, 47, 0, 0,
    0, 0, 0, 176, 179, 0, 0, 0, 0, 0, 44, 254, 57, 0, 0, 0, 0, 0, 166, 189, 0, 0, 0, 0, 0, 36, 252,
    66, 0, 0, 0, 0, 0, 156, 199, 0, 0, 0, 0, 0, 28, 249, 76, 0, 0, 0, 0, 0, 146, 209, 0, 0, 0, 0,
    0, 22, 246, 86, 0, 0, 0, 0, 0, 136, 217, 2, 0, 0, 0, 0, 16, 242, 97, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 76,
    212, 248, 213, 80, 0, 0, 49, 250, 114, 9, 109, 251, 51, 0, 160, 214, 0, 0, 0, 210, 165, 0, 222,
    155, 0, 0, 0, 149, 228, 0, 252, 128, 69, 241, 74, 122, 255, 5, 255, 121, 73, 242, 76, 114, 255,
    0, 252, 128, 0, 0, 0, 122, 255, 0, 222, 155, 0, 0, 0, 149, 228, 0, 160, 214, 0, 0, 0, 210, 165,
    0, 49, 250, 113, 8, 108, 251, 52, 0, 0, 77, 213, 249, 215, 81, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2,
    72, 176, 252, 192, 0, 0, 0, 49, 184, 81, 188, 192, 0, 0, 0, 0, 0, 0, 184, 192, 0, 0, 0, 0, 0,
    0, 184, 192, 0, 0, 0, 0, 0, 0, 184, 192, 0, 0, 0, 0, 0, 0, 184, 192, 0, 0, 0, 0, 0, 0, 184,
    192, 0, 0, 0, 0, 0, 0, 184, 192, 0, 0, 0, 0, 0, 0, 184, 192, 0, 0, 0, 0, 0, 0, 184, 192, 0, 0,
    0, 4, 255, 255, 255, 255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 41, 163, 227, 240, 193, 63, 0,
    0, 204, 181, 40, 15, 134, 249, 50, 0, 115, 2, 0, 0, 1, 234, 144, 0, 0, 0, 0, 0, 0, 229, 163, 0,
    0, 0, 0, 0, 65, 255, 91, 0, 0, 0, 0, 15, 221, 194, 2, 0, 0, 0, 5, 187, 222, 23, 0, 0, 0, 1,
    162, 234, 37, 0, 0, 0, 0, 136, 241, 49, 0, 0, 0, 0, 111, 246, 61, 0, 0, 0, 0, 0, 228, 255, 255,
    255, 255, 255, 192, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 27, 141, 222, 241, 194, 64, 0, 0, 142, 103, 30,
    15, 125, 249, 48, 0, 0, 0, 0, 0, 0, 230, 136, 0, 0, 0, 0, 0, 0, 229, 146, 0, 0, 0, 0, 17, 133,
    245, 49, 0, 0, 28, 255, 255, 246, 82, 0, 0, 0, 0, 0, 16, 103, 248, 84, 0, 0, 0, 0, 0, 0, 170,
    206, 0, 0, 0, 0, 0, 0, 171, 218, 0, 190, 71, 18, 17, 101, 252, 127, 0, 63, 179, 232, 242, 207,
    103, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 52, 252, 220, 0, 0, 0, 0, 6, 211, 221, 220, 0, 0,
    0, 0, 130, 173, 156, 220, 0, 0, 0, 48, 239, 29, 156, 220, 0, 0, 4, 207, 117, 0, 156, 220, 0, 0,
    125, 212, 5, 0, 156, 220, 0, 34, 248, 62, 0, 0, 156, 220, 0, 64, 255, 255, 255, 255, 255, 255,
    255, 0, 0, 0, 0, 0, 156, 220, 0, 0, 0, 0, 0, 0, 156, 220, 0, 0, 0, 0, 0, 0, 156, 220, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 124, 255, 255, 255, 255, 255, 12, 0, 124, 220, 0, 0, 0, 0, 0, 0, 124, 220,
    0, 0, 0, 0, 0, 0, 124, 220, 0, 0, 0, 0, 0, 0, 124, 249, 239, 240, 194, 63, 0, 0, 103, 91, 16,
    30, 155, 252, 54, 0, 0, 0, 0, 0, 2, 219, 166, 0, 0, 0, 0, 0, 0, 178, 203, 0, 0, 0, 0, 0, 2,
    218, 176, 0, 178, 66, 15, 27, 148, 252, 63, 0, 67, 192, 238, 235, 186, 57, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 35, 173, 239, 240, 135, 6, 0, 22, 232, 164, 28, 12, 113, 61, 0, 138, 219, 4, 0, 0,
    0, 0, 0, 213, 136, 0, 0, 0, 0, 0, 0, 249, 123, 181, 246, 224, 135, 7, 5, 255, 245, 103, 13, 61,
    237, 136, 0, 252, 194, 0, 0, 0, 141, 234, 0, 224, 160, 0, 0, 0, 111, 255, 0, 167, 193, 0, 0, 0,
    141, 232, 0, 57, 252, 101, 12, 60, 237, 132, 0, 0, 81, 211, 248, 222, 130, 6, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 252, 255, 255, 255, 255, 255, 225, 0, 0, 0, 0, 0, 5, 235, 148, 0, 0, 0, 0, 0, 82, 255,
    51, 0, 0, 0, 0, 0, 179, 210, 0, 0, 0, 0, 0, 24, 251, 113, 0, 0, 0, 0, 0, 118, 250, 22, 0, 0, 0,
    0, 0, 214, 175, 0, 0, 0, 0, 0, 56, 255, 78, 0, 0, 0, 0, 0, 153, 233, 4, 0, 0, 0, 0, 9, 240,
    140, 0, 0, 0, 0, 0, 91, 255, 44, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 109, 216, 246, 218,
    113, 0, 0, 99, 253, 83, 11, 75, 251, 104, 0, 180, 195, 0, 0, 0, 187, 187, 0, 175, 193, 0, 0, 0,
    185, 182, 0, 62, 245, 78, 10, 73, 244, 68, 0, 0, 109, 251, 255, 252, 115, 0, 0, 125, 236, 63,
    10, 61, 233, 133, 0, 242, 137, 0, 0, 0, 130, 248, 2, 246, 138, 0, 0, 0, 130, 249, 0, 165, 237,
    64, 9, 58, 232, 171, 0, 12, 139, 223, 248, 224, 142, 13, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 6, 129,
    220, 247, 210, 79, 0, 0, 135, 236, 61, 13, 108, 252, 52, 0, 234, 137, 0, 0, 0, 200, 161, 6,
    255, 107, 0, 0, 0, 164, 219, 0, 235, 135, 0, 0, 0, 199, 248, 0, 140, 234, 58, 12, 106, 245,
    255, 0, 8, 139, 225, 246, 179, 127, 245, 0, 0, 0, 0, 0, 0, 140, 208, 0, 0, 0, 0, 0, 4, 221,
    133, 0, 60, 110, 18, 27, 164, 230, 20, 0, 6, 137, 233, 240, 173, 35, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 108, 255, 108, 0, 0, 0, 0, 0, 108, 255, 108, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 108, 255, 108, 0, 0, 0, 0,
    0, 108, 255, 108, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 108, 255, 108, 0, 0, 0, 0, 0, 108, 255, 108, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    84, 255, 132, 0, 0, 0, 0, 0, 96, 255, 106, 0, 0, 0, 0, 0, 162, 224, 7, 0, 0, 0, 0, 1, 231, 90,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 73, 169, 0, 0, 0,
    40, 136, 229, 236, 150, 13, 102, 199, 246, 169, 78, 5, 0, 92, 255, 191, 28, 0, 0, 0, 0, 13,
    103, 200, 246, 170, 78, 6, 0, 0, 0, 0, 40, 137, 229, 237, 152, 0, 0, 0, 0, 0, 3, 74, 170, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 92, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 92, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 85, 172, 76, 4, 0, 0, 0, 0, 30, 147, 234, 231,
    139, 43, 0, 0, 0, 0, 4, 75, 166, 245, 202, 105, 0, 0, 0, 0, 0, 25, 186, 255, 0, 0, 5, 76, 167,
    245, 203, 106, 31, 149, 235, 231, 140, 43, 0, 0, 85, 173, 77, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 3, 99, 204, 244, 224, 122, 0, 0, 52, 156, 47, 10, 94, 254, 94, 0, 0, 0, 0, 0, 0, 235,
    145, 0, 0, 0, 0, 0, 82, 255, 78, 0, 0, 0, 0, 71, 248, 130, 0, 0, 0, 0, 21, 242, 138, 0, 0, 0,
    0, 0, 78, 255, 17, 0, 0, 0, 0, 0, 96, 255, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 112, 255,
    12, 0, 0, 0, 0, 0, 112, 255, 12, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 50, 175, 236, 242, 192,
    51, 0, 74, 237, 109, 23, 14, 101, 237, 16, 236, 72, 0, 0, 0, 0, 160, 108, 186, 0, 15, 164, 239,
    210, 165, 170, 113, 0, 154, 184, 22, 42, 223, 196, 83, 0, 232, 60, 0, 0, 120, 195, 84, 0, 232,
    59, 0, 0, 120, 164, 120, 0, 154, 184, 22, 41, 223, 95, 204, 0, 15, 164, 240, 212, 161, 7, 221,
    108, 0, 0, 0, 0, 0, 0, 47, 231, 146, 42, 5, 0, 0, 0, 0, 23, 140, 216, 247, 240, 99, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    136, 255, 142, 0, 0, 0, 0, 0, 214, 224, 221, 0, 0, 0, 0, 35, 255, 91, 255, 43, 0, 0, 0, 114,
    233, 1, 226, 121, 0, 0, 0, 192, 164, 0, 157, 199, 0, 0, 18, 251, 93, 0, 86, 254, 23, 0, 93,
    254, 24, 0, 18, 253, 100, 0, 171, 255, 255, 255, 255, 255, 178, 6, 242, 117, 0, 0, 0, 114, 246,
    71, 255, 49, 0, 0, 0, 44, 255, 149, 236, 1, 0, 0, 0, 0, 230, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 200,
    255, 255, 250, 220, 130, 7, 0, 200, 180, 0, 5, 57, 236, 139, 0, 200, 180, 0, 0, 0, 154, 221, 0,
    200, 180, 0, 0, 0, 161, 227, 0, 200, 180, 0, 5, 62, 241, 134, 0, 200, 255, 255, 255, 255, 178,
    9, 0, 200, 180, 0, 4, 42, 195, 194, 0, 200, 180, 0, 0, 0, 64, 255, 0, 200, 180, 0, 0, 0, 57,
    255, 0, 200, 180, 0, 3, 35, 182, 228, 0, 200, 255, 255, 252, 228, 167, 39, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 14, 142, 227, 245, 196, 61, 0, 5, 200, 203, 45, 11, 107, 216, 0, 106, 251, 30, 0, 0,
    0, 85, 0, 192, 195, 0, 0, 0, 0, 0, 0, 236, 156, 0, 0, 0, 0, 0, 0, 248, 146, 0, 0, 0, 0, 0, 0,
    236, 156, 0, 0, 0, 0, 0, 0, 194, 195, 0, 0, 0, 0, 0, 0, 110, 250, 29, 0, 0, 0, 84, 0, 7, 205,
    201, 44, 10, 104, 216, 0, 0, 16, 146, 228, 245, 197, 61, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 255,
    250, 223, 150, 26, 0, 0, 255, 124, 6, 46, 180, 228, 22, 0, 255, 124, 0, 0, 8, 231, 147, 0, 255,
    124, 0, 0, 0, 161, 225, 0, 255, 124, 0, 0, 0, 128, 255, 0, 255, 124, 0, 0, 0, 118, 255, 0, 255,
    124, 0, 0, 0, 127, 255, 0, 255, 124, 0, 0, 0, 160, 226, 0, 255, 124, 0, 0, 7, 230, 149, 0, 255,
    124, 5, 45, 178, 230, 24, 0, 255, 255, 250, 224, 152, 27, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 144,
    255, 255, 255, 255, 255, 240, 0, 144, 236, 0, 0, 0, 0, 0, 0, 144, 236, 0, 0, 0, 0, 0, 0, 144,
    236, 0, 0, 0, 0, 0, 0, 144, 236, 0, 0, 0, 0, 0, 0, 144, 255, 255, 255, 255, 255, 184, 0, 144,
    236, 0, 0, 0, 0, 0, 0, 144, 236, 0, 0, 0, 0, 0, 0, 144, 236, 0, 0, 0, 0, 0, 0, 144, 236, 0, 0,
    0, 0, 0, 0, 144, 255, 255, 255, 255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 76, 255, 255, 255,
    255, 255, 255, 0, 76, 255, 48, 0, 0, 0, 0, 0, 76, 255, 48, 0, 0, 0, 0, 0, 76, 255, 48, 0, 0, 0,
    0, 0, 76, 255, 48, 0, 0, 0, 0, 0, 76, 255, 255, 255, 255, 255, 176, 0, 76, 255, 48, 0, 0, 0, 0,
    0, 76, 255, 48, 0, 0, 0, 0, 0, 76, 255, 48, 0, 0, 0, 0, 0, 76, 255, 48, 0, 0, 0, 0, 0, 76, 255,
    48, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 39, 172, 238, 239, 178, 40, 0, 36, 237, 156,
    26, 16, 138, 183, 0, 174, 212, 2, 0, 0, 0, 86, 9, 251, 128, 0, 0, 0, 0, 0, 48, 255, 89, 0, 0,
    0, 0, 0, 60, 255, 78, 0, 0, 236, 255, 255, 48, 255, 88, 0, 0, 0, 84, 255, 10, 251, 124, 0, 0,
    0, 84, 255, 0, 178, 203, 0, 0, 0, 84, 255, 0, 40, 240, 145, 22, 13, 141, 255, 0, 0, 43, 177,
    240, 242, 202, 98, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 124, 0, 0, 0, 116, 255, 0, 255, 124, 0, 0,
    0, 116, 255, 0, 255, 124, 0, 0, 0, 116, 255, 0, 255, 124, 0, 0, 0, 116, 255, 0, 255, 124, 0, 0,
    0, 116, 255, 0, 255, 255, 255, 255, 255, 255, 255, 0, 255, 124, 0, 0, 0, 116, 255, 0, 255, 124,
    0, 0, 0, 116, 255, 0, 255, 124, 0, 0, 0, 116, 255, 0, 255, 124, 0, 0, 0, 116, 255, 0, 255, 124,
    0, 0, 0, 116, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 136, 255, 255, 255, 255, 255, 140, 0, 0, 0, 60,
    255, 64, 0, 0, 0, 0, 0, 60, 255, 64, 0, 0, 0, 0, 0, 60, 255, 64, 0, 0, 0, 0, 0, 60, 255, 64, 0,
    0, 0, 0, 0, 60, 255, 64, 0, 0, 0, 0, 0, 60, 255, 64, 0, 0, 0, 0, 0, 60, 255, 64, 0, 0, 0, 0, 0,
    60, 255, 64, 0, 0, 0, 0, 0, 60, 255, 64, 0, 0, 0, 136, 255, 255, 255, 255, 255, 140, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 68, 255, 255, 255, 255, 0, 0, 0, 0, 0, 0, 124, 255, 0, 0, 0, 0, 0, 0, 124,
    255, 0, 0, 0, 0, 0, 0, 124, 255, 0, 0, 0, 0, 0, 0, 124, 255, 0, 0, 0, 0, 0, 0, 124, 255, 0, 0,
    0, 0, 0, 0, 124, 255, 0, 0, 0, 0, 0, 0, 132, 245, 0, 45, 54, 0, 0, 0, 164, 212, 0, 52, 238, 86,
    11, 62, 242, 129, 0, 3, 105, 205, 246, 234, 148, 7, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 124,
    0, 0, 0, 94, 253, 0, 255, 124, 0, 0, 82, 252, 109, 0, 255, 124, 0, 71, 249, 123, 0, 0, 255,
    124, 61, 246, 137, 0, 0, 0, 255, 174, 241, 203, 0, 0, 0, 0, 255, 255, 201, 255, 68, 0, 0, 0,
    255, 178, 2, 184, 225, 14, 0, 0, 255, 124, 0, 31, 243, 156, 0, 0, 255, 124, 0, 0, 110, 255, 73,
    0, 255, 124, 0, 0, 2, 198, 228, 0, 255, 124, 0, 0, 0, 41, 249, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 108,
    255, 16, 0, 0, 0, 0, 0, 108, 255, 16, 0, 0, 0, 0, 0, 108, 255, 16, 0, 0, 0, 0, 0, 108, 255, 16,
    0, 0, 0, 0, 0, 108, 255, 16, 0, 0, 0, 0, 0, 108, 255, 16, 0, 0, 0, 0, 0, 108, 255, 16, 0, 0, 0,
    0, 0, 108, 255, 16, 0, 0, 0, 0, 0, 108, 255, 16, 0, 0, 0, 0, 0, 108, 255, 16, 0, 0, 0, 0, 0,
    108, 255, 255, 255, 255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 96, 255, 199, 0, 0, 0, 197, 255,
    96, 255, 231, 32, 0, 29, 233, 253, 96, 255, 148, 118, 0, 117, 151, 252, 96, 255, 61, 206, 0,
    205, 64, 252, 96, 255, 1, 228, 75, 230, 2, 252, 96, 255, 0, 143, 231, 146, 0, 252, 96, 255, 0,
    56, 255, 59, 0, 252, 96, 255, 0, 0, 0, 0, 0, 252, 96, 255, 0, 0, 0, 0, 0, 252, 96, 255, 0, 0,
    0, 0, 0, 252, 96, 255, 0, 0, 0, 0, 0, 252, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 252, 252, 27, 0, 0,
    108, 255, 0, 252, 255, 128, 0, 0, 108, 255, 0, 252, 198, 228, 3, 0, 108, 255, 0, 252, 120, 229,
    80, 0, 108, 255, 0, 252, 116, 129, 184, 0, 108, 255, 0, 252, 116, 28, 250, 34, 108, 255, 0,
    252, 116, 0, 177, 136, 108, 255, 0, 252, 116, 0, 73, 234, 114, 255, 0, 252, 116, 0, 2, 222,
    197, 255, 0, 252, 116, 0, 0, 121, 255, 255, 0, 252, 116, 0, 0, 22, 249, 255, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 92, 216, 249, 218, 98, 0, 0, 71, 253, 92, 8, 87, 253, 78, 0, 188, 189, 0, 0, 0,
    184, 195, 2, 247, 134, 0, 0, 0, 128, 251, 24, 255, 111, 0, 0, 0, 104, 255, 33, 255, 105, 0, 0,
    0, 98, 255, 24, 255, 111, 0, 0, 0, 104, 255, 2, 248, 134, 0, 0, 0, 128, 252, 0, 191, 188, 0, 0,
    0, 183, 196, 0, 77, 253, 90, 7, 86, 253, 80, 0, 0, 97, 218, 250, 220, 100, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 144, 255, 255, 253, 225, 157, 24, 0, 144, 236, 0, 3, 53, 222, 202, 0, 144, 236, 0, 0,
    0, 93, 255, 0, 144, 236, 0, 0, 0, 57, 255, 0, 144, 236, 0, 0, 0, 93, 255, 0, 144, 236, 0, 2,
    53, 221, 206, 0, 144, 255, 255, 253, 226, 161, 27, 0, 144, 236, 0, 0, 0, 0, 0, 0, 144, 236, 0,
    0, 0, 0, 0, 0, 144, 236, 0, 0, 0, 0, 0, 0, 144, 236, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 92, 216, 249, 218, 98, 0, 0, 71, 253, 92, 8, 87, 253, 78, 0, 188, 189, 0, 0, 0, 184, 195, 2,
    247, 134, 0, 0, 0, 128, 251, 24, 255, 111, 0, 0, 0, 104, 255, 33, 255, 105, 0, 0, 0, 98, 255,
    24, 255, 111, 0, 0, 0, 104, 255, 2, 247, 134, 0, 0, 0, 128, 250, 0, 189, 188, 0, 0, 0, 183,
    197, 0, 73, 253, 90, 7, 86, 253, 84, 0, 0, 95, 218, 253, 255, 130, 0, 0, 0, 0, 0, 6, 192, 217,
    25, 0, 0, 0, 0, 0, 17, 194, 61, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 244, 255, 255, 242, 206, 97, 0, 0, 244, 136, 0, 15, 115, 255, 94, 0, 244, 136, 0, 0,
    0, 214, 181, 0, 244, 136, 0, 0, 0, 211, 189, 0, 244, 136, 0, 11, 100, 254, 88, 0, 244, 255,
    255, 255, 238, 73, 0, 0, 244, 136, 0, 28, 194, 200, 3, 0, 244, 136, 0, 0, 35, 251, 102, 0, 244,
    136, 0, 0, 0, 166, 222, 3, 244, 136, 0, 0, 0, 55, 255, 87, 244, 136, 0, 0, 0, 0, 200, 204, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 2, 110, 213, 245, 212, 118, 10, 0, 124, 241, 77, 11, 58, 217, 104, 0,
    223, 137, 0, 0, 0, 24, 77, 0, 234, 135, 0, 0, 0, 0, 0, 0, 139, 241, 103, 19, 0, 0, 0, 0, 1, 98,
    194, 248, 214, 118, 4, 0, 0, 0, 0, 5, 79, 233, 154, 0, 0, 0, 0, 0, 0, 119, 244, 0, 116, 1, 0,
    0, 0, 120, 242, 0, 216, 176, 41, 10, 68, 233, 159, 0, 44, 162, 225, 246, 218, 132, 10, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 168, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 56, 255, 68, 0, 0, 0, 0, 0, 56,
    255, 68, 0, 0, 0, 0, 0, 56, 255, 68, 0, 0, 0, 0, 0, 56, 255, 68, 0, 0, 0, 0, 0, 56, 255, 68, 0,
    0, 0, 0, 0, 56, 255, 68, 0, 0, 0, 0, 0, 56, 255, 68, 0, 0, 0, 0, 0, 56, 255, 68, 0, 0, 0, 0, 0,
    56, 255, 68, 0, 0, 0, 0, 0, 56, 255, 68, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 236, 144, 0, 0, 0,
    136, 244, 0, 236, 144, 0, 0, 0, 136, 244, 0, 236, 144, 0, 0, 0, 136, 244, 0, 236, 144, 0, 0, 0,
    136, 244, 0, 236, 144, 0, 0, 0, 136, 244, 0, 236, 144, 0, 0, 0, 136, 244, 0, 235, 144, 0, 0, 0,
    136, 243, 0, 229, 144, 0, 0, 0, 136, 236, 0, 207, 158, 0, 0, 0, 150, 213, 0, 126, 240, 71, 12,
    67, 238, 131, 0, 3, 116, 217, 246, 218, 121, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 111, 254, 22, 0, 0, 0,
    16, 253, 36, 255, 88, 0, 0, 0, 81, 255, 0, 218, 155, 0, 0, 0, 148, 225, 0, 143, 223, 0, 0, 0,
    216, 150, 0, 69, 255, 34, 0, 27, 255, 76, 0, 6, 243, 101, 0, 94, 247, 10, 0, 0, 176, 168, 0,
    161, 183, 0, 0, 0, 101, 234, 1, 228, 108, 0, 0, 0, 27, 255, 88, 255, 34, 0, 0, 0, 0, 208, 218,
    215, 0, 0, 0, 0, 0, 133, 255, 141, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 126, 0, 0, 0, 0, 0, 119, 243,
    157, 0, 0, 0, 0, 0, 149, 206, 187, 0, 0, 0, 0, 0, 179, 168, 217, 0, 96, 255, 98, 0, 209, 130,
    246, 0, 150, 238, 153, 0, 239, 92, 255, 21, 204, 135, 208, 13, 255, 53, 254, 58, 247, 25, 247,
    53, 255, 15, 226, 137, 211, 0, 204, 134, 233, 0, 188, 220, 153, 0, 146, 218, 195, 0, 150, 255,
    95, 0, 88, 255, 157, 0, 111, 255, 37, 0, 29, 255, 119, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 29, 244,
    129, 0, 0, 0, 60, 255, 0, 116, 246, 31, 0, 2, 207, 181, 0, 4, 210, 171, 0, 105, 244, 31, 0, 0,
    59, 254, 83, 237, 114, 0, 0, 0, 0, 157, 253, 204, 3, 0, 0, 0, 0, 109, 255, 154, 0, 0, 0, 0, 25,
    240, 174, 252, 50, 0, 0, 0, 172, 215, 6, 174, 199, 1, 0, 76, 255, 65, 0, 35, 249, 99, 12, 225,
    163, 0, 0, 0, 141, 235, 143, 239, 23, 0, 0, 0, 16, 236, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 115, 250, 35,
    0, 0, 0, 32, 249, 5, 217, 170, 0, 0, 0, 166, 221, 0, 75, 255, 56, 0, 51, 254, 80, 0, 0, 183,
    196, 0, 189, 188, 0, 0, 0, 40, 251, 152, 251, 43, 0, 0, 0, 0, 144, 255, 147, 0, 0, 0, 0, 0, 60,
    255, 64, 0, 0, 0, 0, 0, 60, 255, 64, 0, 0, 0, 0, 0, 60, 255, 64, 0, 0, 0, 0, 0, 60, 255, 64, 0,
    0, 0, 0, 0, 60, 255, 64, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 180, 255, 255, 255, 255, 255, 255,
    0, 0, 0, 0, 0, 0, 157, 252, 0, 0, 0, 0, 0, 62, 254, 137, 0, 0, 0, 0, 6, 215, 218, 8, 0, 0, 0,
    0, 128, 254, 63, 0, 0, 0, 0, 39, 248, 152, 0, 0, 0, 0, 1, 192, 228, 14, 0, 0, 0, 0, 99, 255,
    77, 0, 0, 0, 0, 22, 237, 168, 0, 0, 0, 0, 0, 163, 236, 22, 0, 0, 0, 0, 0, 220, 255, 255, 255,
    255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 156, 255, 255, 128, 0, 0, 0, 0, 156, 188, 0, 0,
    0, 0, 0, 0, 156, 188, 0, 0, 0, 0, 0, 0, 156, 188, 0, 0, 0, 0, 0, 0, 156, 188, 0, 0, 0, 0, 0, 0,
    156, 188, 0, 0, 0, 0, 0, 0, 156, 188, 0, 0, 0, 0, 0, 0, 156, 188, 0, 0, 0, 0, 0, 0, 156, 188,
    0, 0, 0, 0, 0, 0, 156, 188, 0, 0, 0, 0, 0, 0, 156, 188, 0, 0, 0, 0, 0, 0, 156, 188, 0, 0, 0, 0,
    0, 0, 156, 255, 255, 128, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 17, 242, 96, 0, 0, 0, 0, 0, 0, 136, 217, 2, 0, 0, 0, 0, 0, 22, 246, 86, 0, 0, 0, 0, 0, 0,
    146, 208, 0, 0, 0, 0, 0, 0, 29, 249, 76, 0, 0, 0, 0, 0, 0, 156, 199, 0, 0, 0, 0, 0, 0, 36, 252,
    66, 0, 0, 0, 0, 0, 0, 166, 189, 0, 0, 0, 0, 0, 0, 44, 254, 56, 0, 0, 0, 0, 0, 0, 176, 179, 0,
    0, 0, 0, 0, 0, 53, 254, 47, 0, 0, 0, 0, 0, 0, 186, 170, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 120, 255, 255, 164, 0, 0, 0, 0,
    0, 0, 180, 164, 0, 0, 0, 0, 0, 0, 180, 164, 0, 0, 0, 0, 0, 0, 180, 164, 0, 0, 0, 0, 0, 0, 180,
    164, 0, 0, 0, 0, 0, 0, 180, 164, 0, 0, 0, 0, 0, 0, 180, 164, 0, 0, 0, 0, 0, 0, 180, 164, 0, 0,
    0, 0, 0, 0, 180, 164, 0, 0, 0, 0, 0, 0, 180, 164, 0, 0, 0, 0, 0, 0, 180, 164, 0, 0, 0, 0, 0, 0,
    180, 164, 0, 0, 0, 0, 120, 255, 255, 164, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 140, 255, 146, 0, 0, 0, 0, 97, 244, 108, 242, 104, 0, 0, 61,
    242, 69, 0, 64, 242, 67, 33, 231, 80, 0, 0, 0, 74, 232, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 143, 208, 6,
    0, 0, 0, 0, 0, 4, 192, 133, 0, 0, 0, 0, 0, 0, 22, 223, 56, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    11, 123, 216, 249, 220, 119, 1, 0, 95, 130, 31, 8, 63, 241, 103, 0, 0, 0, 0, 0, 0, 165, 177, 0,
    23, 155, 226, 251, 255, 255, 190, 0, 188, 201, 46, 5, 0, 161, 192, 1, 249, 96, 0, 0, 1, 212,
    192, 0, 207, 181, 21, 22, 141, 247, 192, 0, 41, 192, 245, 233, 139, 155, 192, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 152, 196, 0,
    0, 0, 0, 0, 0, 152, 196, 0, 0, 0, 0, 0, 0, 152, 196, 0, 0, 0, 0, 0, 0, 152, 197, 138, 241, 239,
    148, 6, 0, 152, 254, 146, 17, 57, 234, 129, 0, 152, 242, 9, 0, 0, 128, 238, 0, 152, 208, 0, 0,
    0, 84, 255, 0, 152, 207, 0, 0, 0, 85, 255, 0, 152, 242, 9, 0, 0, 127, 236, 0, 152, 254, 147,
    17, 56, 233, 127, 0, 152, 198, 139, 242, 239, 148, 6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 19, 153,
    230, 245, 192, 57, 0, 6, 209, 204, 51, 12, 55, 133, 0, 88, 255, 38, 0, 0, 0, 0, 0, 138, 232, 0,
    0, 0, 0, 0, 0, 138, 232, 0, 0, 0, 0, 0, 0, 88, 255, 39, 0, 0, 0, 0, 0, 6, 209, 206, 52, 11, 52,
    130, 0, 0, 19, 153, 230, 246, 192, 49, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 184, 160, 0, 0, 0, 0, 0, 0, 184, 160,
    0, 0, 0, 0, 0, 0, 184, 160, 0, 3, 140, 236, 243, 147, 187, 160, 0, 117, 239, 64, 17, 139, 254,
    160, 0, 226, 139, 0, 0, 5, 236, 160, 9, 255, 96, 0, 0, 0, 197, 160, 8, 254, 95, 0, 0, 0, 197,
    160, 0, 225, 139, 0, 0, 6, 236, 160, 0, 119, 238, 62, 16, 139, 254, 160, 0, 4, 142, 237, 243,
    145, 187, 160, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 83, 206, 248, 229, 121, 0, 0, 89, 255, 121, 16,
    59, 232, 98, 0, 219, 188, 0, 0, 0, 118, 217, 14, 255, 116, 0, 0, 0, 67, 255, 14, 255, 255, 255,
    255, 255, 255, 255, 0, 219, 106, 0, 0, 0, 0, 0, 0, 90, 230, 74, 13, 24, 89, 167, 0, 0, 81, 200,
    247, 232, 167, 44, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 133, 233, 255, 200, 0, 0, 0, 54, 255, 58, 0, 0, 0, 0, 0, 92,
    249, 0, 0, 0, 0, 148, 255, 255, 255, 255, 255, 200, 0, 0, 0, 96, 248, 0, 0, 0, 0, 0, 0, 96,
    248, 0, 0, 0, 0, 0, 0, 96, 248, 0, 0, 0, 0, 0, 0, 96, 248, 0, 0, 0, 0, 0, 0, 96, 248, 0, 0, 0,
    0, 0, 0, 96, 248, 0, 0, 0, 0, 0, 0, 96, 248, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 137, 237,
    243, 155, 188, 160, 0, 112, 240, 68, 16, 134, 253, 160, 0, 223, 141, 0, 0, 5, 235, 160, 8, 254,
    96, 0, 0, 0, 196, 160, 8, 254, 96, 0, 0, 0, 197, 160, 0, 224, 141, 0, 0, 5, 235, 160, 0, 114,
    240, 68, 15, 134, 250, 160, 0, 3, 139, 238, 242, 149, 188, 155, 0, 0, 0, 0, 0, 0, 214, 122, 0,
    44, 144, 38, 13, 106, 248, 36, 0, 2, 109, 218, 242, 199, 66, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    148, 200, 0, 0, 0, 0, 0, 0, 148, 200, 0, 0, 0, 0, 0, 0, 148, 200, 0, 0, 0, 0, 0, 0, 148, 200,
    120, 230, 241, 163, 8, 0, 148, 249, 133, 15, 56, 246, 108, 0, 148, 235, 3, 0, 0, 184, 162, 0,
    148, 203, 0, 0, 0, 168, 179, 0, 148, 200, 0, 0, 0, 168, 180, 0, 148, 200, 0, 0, 0, 168, 180, 0,
    148, 200, 0, 0, 0, 168, 180, 0, 148, 200, 0, 0, 0, 168, 180, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    4, 255, 84, 0, 0, 0, 0, 0, 4, 255, 84, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 32, 255, 255, 255, 84,
    0, 0, 0, 0, 0, 4, 255, 84, 0, 0, 0, 0, 0, 4, 255, 84, 0, 0, 0, 0, 0, 4, 255, 84, 0, 0, 0, 0, 0,
    4, 255, 84, 0, 0, 0, 0, 0, 4, 255, 84, 0, 0, 0, 0, 0, 4, 255, 84, 0, 0, 0, 180, 255, 255, 255,
    255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 156, 192, 0, 0, 0, 0, 0, 0, 156, 192, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 236, 255, 255, 192, 0, 0, 0, 0, 0, 0, 156, 192, 0, 0, 0, 0, 0, 0,
    156, 192, 0, 0, 0, 0, 0, 0, 156, 192, 0, 0, 0, 0, 0, 0, 156, 192, 0, 0, 0, 0, 0, 0, 156, 192,
    0, 0, 0, 0, 0, 0, 156, 192, 0, 0, 0, 0, 0, 0, 156, 192, 0, 0, 0, 0, 0, 0, 164, 180, 0, 0, 0, 0,
    0, 31, 230, 126, 0, 0, 0, 164, 255, 243, 169, 13, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 68, 255, 32, 0, 0, 0, 0, 0, 68, 255, 32, 0, 0, 0, 0, 0, 68, 255, 32, 0, 0, 0, 0, 0,
    68, 255, 32, 0, 19, 204, 184, 0, 68, 255, 32, 26, 213, 169, 6, 0, 68, 255, 65, 221, 155, 2, 0,
    0, 68, 255, 241, 252, 108, 0, 0, 0, 68, 255, 120, 107, 248, 51, 0, 0, 68, 255, 32, 0, 174, 220,
    14, 0, 68, 255, 32, 0, 17, 225, 171, 0, 68, 255, 32, 0, 0, 58, 251, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    212, 255, 255, 176, 0, 0, 0, 0, 0, 0, 172, 176, 0, 0, 0, 0, 0, 0, 172, 176, 0, 0, 0, 0, 0, 0,
    172, 176, 0, 0, 0, 0, 0, 0, 172, 176, 0, 0, 0, 0, 0, 0, 172, 176, 0, 0, 0, 0, 0, 0, 172, 176,
    0, 0, 0, 0, 0, 0, 172, 176, 0, 0, 0, 0, 0, 0, 161, 184, 0, 0, 0, 0, 0, 0, 107, 240, 38, 0, 0,
    0, 0, 0, 6, 157, 240, 255, 148, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 52, 255, 166, 240, 146, 159, 241, 159,
    52, 255, 72, 83, 255, 111, 44, 255, 52, 255, 11, 24, 255, 48, 0, 244, 52, 255, 4, 16, 255, 40,
    0, 236, 52, 255, 4, 16, 255, 40, 0, 236, 52, 255, 4, 16, 255, 40, 0, 236, 52, 255, 4, 16, 255,
    40, 0, 236, 52, 255, 4, 16, 255, 40, 0, 236, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 148, 200, 120, 230, 241, 163, 8, 0, 148, 249,
    133, 15, 56, 246, 108, 0, 148, 235, 3, 0, 0, 184, 162, 0, 148, 203, 0, 0, 0, 168, 179, 0, 148,
    200, 0, 0, 0, 168, 180, 0, 148, 200, 0, 0, 0, 168, 180, 0, 148, 200, 0, 0, 0, 168, 180, 0, 148,
    200, 0, 0, 0, 168, 180, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 113, 222, 250, 223, 117, 0, 0, 92, 250, 86, 13, 83, 248, 96, 0,
    202, 169, 0, 0, 0, 163, 209, 0, 239, 124, 0, 0, 0, 117, 246, 0, 239, 124, 0, 0, 0, 118, 246, 0,
    202, 168, 0, 0, 0, 163, 209, 0, 93, 249, 84, 13, 81, 248, 98, 0, 0, 117, 223, 251, 225, 120, 1,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 156, 194, 141, 242, 237, 143, 4, 0, 156, 254, 143, 17, 59, 236, 121, 0, 156, 240, 7, 0, 0,
    132, 228, 0, 156, 204, 0, 0, 0, 88, 255, 0, 156, 203, 0, 0, 0, 89, 255, 0, 156, 240, 7, 0, 0,
    131, 230, 0, 156, 254, 143, 17, 57, 234, 122, 0, 156, 194, 144, 243, 239, 146, 5, 0, 156, 192,
    0, 0, 0, 0, 0, 0, 156, 192, 0, 0, 0, 0, 0, 0, 156, 192, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 124, 231, 246, 161, 168, 188, 0, 93, 247, 78, 15, 115, 254, 188, 0, 201, 165, 0, 0, 0,
    215, 188, 0, 239, 123, 0, 0, 0, 172, 188, 0, 240, 123, 0, 0, 0, 173, 188, 0, 203, 165, 0, 0, 0,
    215, 188, 0, 98, 247, 75, 14, 113, 254, 188, 0, 1, 129, 233, 246, 163, 167, 188, 0, 0, 0, 0, 0,
    0, 160, 188, 0, 0, 0, 0, 0, 0, 160, 188, 0, 0, 0, 0, 0, 0, 160, 188, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 88, 255, 31, 186, 244, 192, 0, 0, 88, 255, 176, 68, 14, 70, 0, 0, 88, 255, 85, 0, 0, 0, 0,
    0, 88, 255, 22, 0, 0, 0, 0, 0, 88, 255, 0, 0, 0, 0, 0, 0, 88, 255, 0, 0, 0, 0, 0, 0, 88, 255,
    0, 0, 0, 0, 0, 0, 88, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 102, 216, 246, 213, 100, 1, 0, 55, 255, 83, 8, 39,
    154, 30, 0, 90, 253, 13, 0, 0, 0, 0, 0, 18, 217, 224, 147, 95, 22, 0, 0, 0, 6, 68, 125, 209,
    241, 45, 0, 0, 0, 0, 0, 5, 229, 127, 0, 98, 130, 39, 8, 75, 249, 79, 0, 13, 126, 217, 246, 214,
    107, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 216, 128, 0, 0, 0, 0, 0, 0, 216, 128, 0, 0, 0, 12, 255, 255, 255, 255, 255,
    255, 144, 0, 0, 0, 216, 128, 0, 0, 0, 0, 0, 0, 216, 128, 0, 0, 0, 0, 0, 0, 216, 128, 0, 0, 0,
    0, 0, 0, 216, 128, 0, 0, 0, 0, 0, 0, 210, 133, 0, 0, 0, 0, 0, 0, 172, 200, 21, 0, 0, 0, 0, 0,
    42, 196, 244, 255, 144, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 148, 200, 0, 0, 0,
    168, 180, 0, 148, 200, 0, 0, 0, 168, 180, 0, 148, 200, 0, 0, 0, 168, 180, 0, 148, 200, 0, 0, 0,
    168, 180, 0, 147, 200, 0, 0, 0, 172, 180, 0, 131, 216, 0, 0, 0, 208, 180, 0, 78, 255, 78, 12,
    106, 248, 180, 0, 1, 145, 237, 238, 143, 171, 180, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 25, 252, 77, 0, 0, 0, 70, 254, 0, 185, 168,
    0, 0, 0, 161, 191, 0, 92, 246, 13, 0, 9, 242, 98, 0, 11, 243, 94, 0, 87, 247, 14, 0, 0, 162,
    185, 0, 178, 168, 0, 0, 0, 69, 252, 42, 250, 75, 0, 0, 0, 2, 229, 208, 234, 4, 0, 0, 0, 0, 139,
    255, 146, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 112, 0, 0, 0, 0, 0, 105, 232, 170, 0, 0, 0, 0, 0, 163, 171, 228, 0, 51, 255,
    54, 0, 221, 109, 255, 29, 119, 226, 123, 22, 255, 48, 234, 87, 188, 91, 193, 80, 240, 2, 174,
    153, 222, 1, 219, 150, 181, 0, 113, 247, 160, 0, 153, 247, 119, 0, 51, 255, 88, 0, 80, 255, 58,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 4, 194, 182, 1, 0, 0, 178, 199, 0, 25, 232, 120, 0, 114, 236, 29, 0, 0, 65, 248, 113, 248,
    71, 0, 0, 0, 0, 126, 255, 133, 0, 0, 0, 0, 2, 185, 248, 192, 3, 0, 0, 0, 130, 230, 42, 227,
    137, 0, 0, 73, 251, 65, 0, 59, 250, 80, 31, 237, 127, 0, 0, 0, 120, 240, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 17, 247, 97, 0, 0,
    0, 44, 255, 0, 162, 197, 0, 0, 0, 143, 215, 0, 60, 255, 41, 0, 5, 235, 114, 0, 0, 213, 141, 0,
    83, 249, 20, 0, 0, 111, 234, 6, 181, 168, 0, 0, 0, 17, 247, 111, 252, 66, 0, 0, 0, 0, 162, 249,
    219, 1, 0, 0, 0, 0, 60, 255, 120, 0, 0, 0, 0, 0, 75, 250, 24, 0, 0, 0, 0, 20, 203, 165, 0, 0,
    0, 0, 168, 251, 190, 23, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 88, 255, 255, 255, 255, 255,
    160, 0, 0, 0, 0, 0, 58, 249, 94, 0, 0, 0, 0, 28, 232, 145, 0, 0, 0, 0, 9, 204, 189, 4, 0, 0, 0,
    0, 166, 221, 19, 0, 0, 0, 0, 120, 243, 44, 0, 0, 0, 0, 70, 252, 81, 0, 0, 0, 0, 0, 132, 255,
    255, 255, 255, 255, 160, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 107, 222, 251, 104, 0, 0, 0, 8, 249, 137, 9, 0, 0, 0, 0,
    30, 255, 68, 0, 0, 0, 0, 0, 32, 255, 64, 0, 0, 0, 0, 0, 41, 255, 57, 0, 0, 0, 0, 12, 138, 246,
    17, 0, 0, 0, 96, 255, 251, 89, 0, 0, 0, 0, 0, 14, 148, 238, 9, 0, 0, 0, 0, 0, 44, 255, 52, 0,
    0, 0, 0, 0, 32, 255, 63, 0, 0, 0, 0, 0, 32, 255, 64, 0, 0, 0, 0, 0, 27, 255, 71, 0, 0, 0, 0, 0,
    4, 244, 147, 10, 0, 0, 0, 0, 0, 96, 220, 251, 104, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 32, 255, 36, 0, 0, 0, 0, 0, 32, 255, 36, 0, 0, 0, 0, 0, 32, 255, 36, 0, 0, 0, 0, 0,
    32, 255, 36, 0, 0, 0, 0, 0, 32, 255, 36, 0, 0, 0, 0, 0, 32, 255, 36, 0, 0, 0, 0, 0, 32, 255,
    36, 0, 0, 0, 0, 0, 32, 255, 36, 0, 0, 0, 0, 0, 32, 255, 36, 0, 0, 0, 0, 0, 32, 255, 36, 0, 0,
    0, 0, 0, 32, 255, 36, 0, 0, 0, 0, 0, 32, 255, 36, 0, 0, 0, 0, 0, 32, 255, 36, 0, 0, 0, 0, 0,
    32, 255, 36, 0, 0, 0, 0, 0, 32, 255, 36, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 96, 251, 222, 104, 0,
    0, 0, 0, 0, 9, 134, 248, 8, 0, 0, 0, 0, 0, 60, 255, 29, 0, 0, 0, 0, 0, 56, 255, 32, 0, 0, 0, 0,
    0, 50, 255, 41, 0, 0, 0, 0, 0, 13, 244, 139, 12, 0, 0, 0, 0, 0, 83, 249, 255, 104, 0, 0, 0, 6,
    234, 148, 14, 0, 0, 0, 0, 44, 255, 44, 0, 0, 0, 0, 0, 55, 255, 32, 0, 0, 0, 0, 0, 56, 255, 32,
    0, 0, 0, 0, 0, 64, 255, 27, 0, 0, 0, 0, 10, 144, 242, 3, 0, 0, 0, 96, 251, 220, 94, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 19, 162, 236, 232, 147, 45, 16, 99, 78, 97, 18,
    33, 124, 220, 239, 162, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

fn hsla_rgba(color: Hsla) -> [u8; 4] {
    let rgba = gpui::Rgba::from(color);
    [
        (rgba.r.clamp(0., 1.) * 255.) as u8,
        (rgba.g.clamp(0., 1.) * 255.) as u8,
        (rgba.b.clamp(0., 1.) * 255.) as u8,
        255,
    ]
}

/// Render a code block to transparent-background PNG bytes.
/// Size is capped so a huge block cannot allocate unbounded
/// memory; over-cap blocks report instead of truncating
/// silently.
pub(super) fn render_code_png(parsed: &FencedCode, theme: &Theme) -> Result<Vec<u8>, String> {
    let lang = language(&parsed.info);
    let tokens = tokenize(lang, &parsed.body);
    // Expand to (char, colour) lines; tabs become 4 spaces.
    let mut lines: Vec<Vec<(char, [u8; 4])>> = vec![Vec::new()];
    for token in &tokens {
        let color = hsla_rgba(token_color(token.kind, theme));
        for ch in token.text.chars() {
            match ch {
                '\n' => lines.push(Vec::new()),
                '\t' => {
                    for _ in 0..4 {
                        lines.last_mut().unwrap().push((' ', color));
                    }
                }
                _ => lines.last_mut().unwrap().push((ch, color)),
            }
        }
    }
    let cols = lines.iter().map(Vec::len).max().unwrap_or(0).max(1);
    let rows = lines.len().max(1);
    if cols > 400 || rows > 2000 {
        return Err(
            t("代码块太大了，透明 PNG 一次最多渲染 400 列 × 2000 行，请拆小一点再复制").to_owned(),
        );
    }
    let pad = 16usize;
    let cell_w = GLYPH_W * PNG_SCALE;
    let cell_h = GLYPH_H * PNG_SCALE;
    let line_h = cell_h + 6;
    let width = pad * 2 + cols * cell_w;
    let height = pad * 2 + rows * line_h;
    // Fully transparent canvas.
    let mut pixels = vec![0u8; width * height * 4];
    let mut blend = |x: usize, y: usize, color: [u8; 4], alpha: u8| {
        if x >= width || y >= height || alpha == 0 {
            return;
        }
        let at = (y * width + x) * 4;
        let a = alpha as u32;
        let inv = 255 - a;
        for channel in 0..3 {
            pixels[at + channel] =
                ((color[channel] as u32 * a + pixels[at + channel] as u32 * inv) / 255) as u8;
        }
        pixels[at + 3] = (a + pixels[at + 3] as u32 * inv / 255).min(255) as u8;
    };
    for (row, line) in lines.iter().enumerate() {
        for (col, (ch, color)) in line.iter().enumerate() {
            let x0 = pad + col * cell_w;
            let y0 = pad + row * line_h;
            if (' '..='~').contains(ch) {
                let glyph = (*ch as usize - 32) * GLYPH_W * GLYPH_H;
                for gy in 0..GLYPH_H {
                    for gx in 0..GLYPH_W {
                        let alpha = GLYPH_ATLAS[glyph + gy * GLYPH_W + gx];
                        for sy in 0..PNG_SCALE {
                            for sx in 0..PNG_SCALE {
                                blend(
                                    x0 + gx * PNG_SCALE + sx,
                                    y0 + gy * PNG_SCALE + sy,
                                    *color,
                                    alpha,
                                );
                            }
                        }
                    }
                }
            } else if !ch.is_whitespace() {
                // Hollow box placeholder for non-ASCII.
                let color = *color;
                for x in 1..cell_w - 1 {
                    blend(x0 + x, y0 + 2, color, 200);
                    blend(x0 + x, y0 + cell_h - 3, color, 200);
                }
                for y in 2..cell_h - 2 {
                    blend(x0 + 1, y0 + y, color, 200);
                    blend(x0 + cell_w - 2, y0 + y, color, 200);
                }
            }
        }
    }
    let buffer =
        image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(width as u32, height as u32, pixels)
            .ok_or_else(|| t("PNG 渲染失败：图片尺寸不对").to_owned())?;
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(buffer)
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|error| tf("PNG 编码失败：{error}", &[("error", error.to_string())]))?;
    Ok(png.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_poses_are_paired_and_directional() {
        use eirvan_settings::AnimationMode;
        // Dropdown starts tucked toward the pill (negative
        // offset, transparent) and settles at rest.
        let (dy0, op0) = dropdown_pose(0., AnimationMode::Full);
        let (dy1, op1) = dropdown_pose(1., AnimationMode::Full);
        assert!(dy0 < 0. && op0 == 0.);
        assert!(dy1 == 0. && op1 == 1.);
        // Exit is the same path reversed: pose(1-t).
        let (exit_dy, exit_op) = dropdown_pose(0., AnimationMode::Full);
        assert_eq!((exit_dy, exit_op), (dy0, op0));
        // Completion rises from below.
        let (cy0, _) = completion_pose(0., AnimationMode::Full);
        assert!(cy0 > 0.);
        assert_eq!(completion_pose(1., AnimationMode::Full), (0., 1.));
        // Reduced fades only; off is the end state.
        assert_eq!(dropdown_pose(0.5, AnimationMode::Reduced).0, 0.);
        assert_eq!(dropdown_pose(0., AnimationMode::Off), (0., 1.));
        assert_eq!(completion_pose(0., AnimationMode::Off), (0., 1.));
    }

    #[test]
    fn lang_choices_include_score_kinds() {
        // Empty query: registry + abc/tab/gongche, score kinds
        // right after the diagram family, not buried at the end.
        let all = lang_choices("");
        let ids: Vec<&str> = all.iter().map(|row| row.id.as_str()).collect();
        for id in ["abc", "tab", "gongche", "rust", "mindmap", "mermaid"] {
            assert!(ids.contains(&id), "missing {id}");
        }
        let graphviz = ids.iter().position(|id| *id == "graphviz").unwrap();
        assert_eq!(ids[graphviz + 1], "abc");
        // Naming a score kind puts it first (Enter picks it).
        assert_eq!(lang_choices("abc")[0].id, "abc");
        assert_eq!(lang_choices("tab")[0].id, "tab");
        assert!(lang_choices("乐谱").iter().any(|row| row.id == "gongche"));
        assert_eq!(lang_choices("rust")[0].id, "rust");
        // Pill names for score fences are not 纯文本.
        assert!(fence_lang_name("abc").contains("ABC"));
        assert!(fence_lang_name("guitar-tab").contains("六线"));
        assert!(fence_lang_name("gongche").contains("工尺"));
        assert_eq!(fence_lang_name("rust"), language("rust").name);
    }

    #[test]
    fn live_render_only_for_native_diagrams() {
        assert!(has_live_render("mermaid"));
        assert!(has_live_render("mindmap"));
        assert!(has_live_render("graphviz"));
        assert!(!has_live_render("plantuml"));
        assert!(!has_live_render("rust"));
        assert!(!has_live_render("abc"));
    }

    #[test]
    fn popup_anchors_under_caret_and_flips() {
        // Under the caret when there is room.
        assert_eq!(
            popup_position(200., 300., 322., 360., 200., 1280., 800.),
            (200., 326.)
        );
        // Near the right edge: clamped inside.
        assert_eq!(
            popup_position(1200., 300., 322., 360., 200., 1280., 800.).0,
            912.
        );
        // Near the bottom: flips above the caret line.
        assert_eq!(
            popup_position(200., 700., 722., 360., 200., 1280., 800.).1,
            496.
        );
        // Tiny viewport: never off the top/left.
        let (left, top) = popup_position(10., 30., 52., 360., 400., 380., 420.);
        assert!(left >= 8. && top >= 8.);
    }

    #[test]
    fn glyph_atlas_shape() {
        assert_eq!(GLYPH_ATLAS.len(), 95 * GLYPH_W * GLYPH_H);
        // Space is blank, 'A' is not.
        assert!(GLYPH_ATLAS[..GLYPH_W * GLYPH_H].iter().all(|a| *a == 0));
        let a = (b'A' as usize - 32) * GLYPH_W * GLYPH_H;
        assert!(
            GLYPH_ATLAS[a..a + GLYPH_W * GLYPH_H]
                .iter()
                .any(|alpha| *alpha > 0)
        );
    }
}
