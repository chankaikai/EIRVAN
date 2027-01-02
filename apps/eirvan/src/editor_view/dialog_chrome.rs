//! Unified tool-dialog chrome + find & replace.
//!
//! One place owns how every tool popup behaves, so the dialogs
//! cannot drift apart again:
//! - only one tool dialog at a time (opening a new one closes
//!   the old — `close_all_tool_dialogs`, called from dispatch);
//! - click outside closes, the header × closes, Esc closes
//!   (Esc chain lives in the root key handler);
//! - dialogs are movable by their title bar (`panel_header`
//!   starts a drag; the offset is kept per dialog key and the
//!   root wrapper shifts the whole card);
//! - the card surface is opaque frosted (theme `popover` is an
//!   opaque frosted colour now — see theme_apply), colourful
//!   header accent when 缤纷多彩 is on, never see-through.
//!
//! Find & replace （查找和替换） lives here too: scope is the
//! captured selection or the whole document, with a live count,
//! previous/next navigation that selects the match in the
//! editor, replace-one and replace-all. Pure matching logic is
//! at the bottom with unit tests; every entry point (ribbon
//! 开始→编辑， menu 编辑， Ctrl+H, tool search, right-click)
//! funnels through `Command` dispatch so the `find_replace`
//! registry switch gates them all. Closing is exempt.

use super::*;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};

/// 缤纷多彩 on/off mirrored for free-function chrome builders
/// (`panel_header`) that have no view handle. Set from the
/// settings every time a shell/ribbon renders; all windows
/// share the same settings, so one flag is enough.
static COLORFUL: AtomicBool = AtomicBool::new(true);

pub(super) fn set_colorful(on: bool) {
    COLORFUL.store(on, Ordering::Relaxed);
}

/// 缤纷多彩 is on only when BOTH the user's setting and the
/// remote `colorful_ui` feature switch allow it. The shell
/// re-syncs this into [`set_colorful`] on every render, so a
/// remote switch-off recolours the whole UI back to the theme
/// foreground on the next frame — no entry point (ribbon,
/// sidebar icons, dialog headers, toasts, settings dots) can
/// keep painting accents while remotely off, and flipping the
/// settings toggle while remotely off changes nothing visible
/// until the switch comes back.
pub(super) fn colorful_enabled(setting: bool, remote: bool) -> bool {
    setting && remote
}

/// Stable pastel hue per label when colourful UI is on.
pub(super) fn colorful_tint(label: &str) -> Option<gpui::Hsla> {
    if !COLORFUL.load(Ordering::Relaxed) {
        return None;
    }
    let mut hash: u32 = 2166136261;
    for byte in label.bytes() {
        hash = (hash ^ u32::from(byte)).wrapping_mul(16777619);
    }
    let hue = f32::from((hash % 12) as u16) / 12.;
    Some(gpui::Hsla {
        h: hue,
        s: 0.55,
        l: 0.45,
        a: 1.,
    })
}

/// GitHub contribution-graph glyph: a 4x3 grid of small rounded
/// squares in heat levels (muted = no writing, deepening
/// primary = more), the 字数统计 / 字数图表 icon everywhere it
/// appears (ribbon, right-click menu, status bar) instead of a
/// generic bar-chart icon. Levels are fixed so the mark is
/// recognisable at 14px; colours come from the theme, and the
/// colourful accent for the label tints the deepest squares
/// when 缤纷多彩 is on.
pub(super) fn heatmap_icon(cx: &App, cell: f32) -> gpui::AnyElement {
    const LEVELS: [[u8; 3]; 4] = [[1, 0, 2], [0, 3, 1], [2, 4, 3], [1, 2, 4]];
    let primary = colorful_tint(t("字数图表")).unwrap_or(cx.theme().primary);
    let mut grid = h_flex().gap(px(1.5)).flex_none();
    for column in LEVELS {
        let mut col = v_flex().gap(px(1.5));
        for level in column {
            let color = match level {
                0 => cx.theme().muted,
                1 => primary.opacity(0.3),
                2 => primary.opacity(0.55),
                3 => primary.opacity(0.8),
                _ => primary,
            };
            col = col.child(div().w(px(cell)).h(px(cell)).rounded(px(1.)).bg(color));
        }
        grid = grid.child(col);
    }
    grid.into_any_element()
}

/// Find & replace state. `selection` is the byte range captured
/// when the dialog opened (or when the scope switched to
/// 选中内容）; it is adjusted as replacements change lengths so
/// the scope keeps covering the same text.
pub(super) struct FindReplaceState {
    pub(super) in_selection: bool,
    pub(super) selection: Range<usize>,
    pub(super) current: Option<usize>,
    pub(super) note: String,
}

/// Tool-dialog key for an opening command, if it opens one.
/// Dispatch closes every other tool dialog before running it.
pub(super) fn tool_dialog_key(command: &Command) -> Option<&'static str> {
    Some(match command {
        Command::OpenWordGoal => "word-goal",
        Command::QuickCapture => "quick-capture",
        Command::OcrImage => "ocr",
        Command::OpenMindMap => "mind-map",
        Command::OpenGraph => "graph",
        Command::OpenBacklinks => "backlinks",
        Command::OpenClipboardHistory => "clipboard",
        Command::OpenSpeech => "speech",
        Command::OpenPomodoro => "pomodoro",
        Command::OpenWebClip => "web-clip",
        Command::OpenCalendar => "calendar",
        Command::OpenTags => "tags",
        Command::OpenEncryptedShare => "share",
        Command::OpenAiWriting => "ai",
        Command::OpenTemplates => "templates",
        Command::OpenFullSearch => "full-search",
        Command::OpenRecentEdits => "recent",
        Command::OpenFavorites => "favorites",
        Command::OpenSplitCompare => "split",
        Command::OpenTodoSummary => "todo",
        Command::OpenCitations => "citations",
        Command::OpenImageCompress => "image-compress",
        Command::OpenResourcePacks => "packs",
        Command::OpenLookup => "lookup",
        Command::OpenDraftBox => "drafts",
        Command::OpenTypography => "typography",
        Command::OpenDocProperties => "doc-props",
        Command::OpenBatchOps => "batch",
        Command::OpenPhrases => "phrases",
        Command::OpenFontManager
        | Command::OpenPrintPreview
        | Command::OpenKeybindings
        | Command::OpenSnapshots
        | Command::OpenNotifications => "plus",
        Command::OpenVanPassword
        | Command::OpenWatermarkExport
        | Command::OpenWordChart
        | Command::OpenPluginDocs => "protected",
        Command::OpenFindReplace => "find-replace",
        Command::OpenThemeStore => "theme-store",
        Command::OpenCollab => "collab",
        _ => return None,
    })
}

/// Dialog key for a close command (title-bar drag + click-outside
/// share the key space with `tool_dialog_key`).
pub(super) fn dialog_key_for_close(command: &Command) -> Option<&'static str> {
    Some(match command {
        Command::CancelWordGoal => "word-goal",
        Command::CancelQuickCapture => "quick-capture",
        Command::CancelOcr => "ocr",
        Command::CloseMindMap => "mind-map",
        Command::CloseGraph => "graph",
        Command::CloseBacklinks => "backlinks",
        Command::CloseClipboardHistory => "clipboard",
        Command::CloseSpeech => "speech",
        Command::ClosePomodoro => "pomodoro",
        Command::CloseWebClip => "web-clip",
        Command::CloseCalendar => "calendar",
        Command::CloseTags => "tags",
        Command::CloseShare => "share",
        Command::CloseAiWriting => "ai",
        Command::CloseTemplates => "templates",
        Command::CloseFullSearch => "full-search",
        Command::CloseRecentEdits => "recent",
        Command::CloseFavorites => "favorites",
        Command::CloseSplitCompare => "split",
        Command::CloseTodoSummary => "todo",
        Command::CloseCitations => "citations",
        Command::CloseImageCompress => "image-compress",
        Command::CloseResourcePacks => "packs",
        Command::CloseLookup => "lookup",
        Command::CloseDraftBox => "drafts",
        Command::CloseTypography => "typography",
        Command::CloseDocProperties => "doc-props",
        Command::CloseBatchOps => "batch",
        Command::ClosePhrases => "phrases",
        Command::ClosePlusPanel => "plus",
        Command::CloseProtected => "protected",
        Command::CloseFindReplace => "find-replace",
        Command::CloseThemeStore => "theme-store",
        Command::CloseCollab => "collab",
        _ => return None,
    })
}

/// Drag offset for a tool dialog, clamped so the title bar
/// can never be dragged off-screen and lost: a generous strip
/// stays reachable on all sides. Whole pixels, so sub-pixel
/// mouse-move storms do not repaint. Both clamp bounds are
/// guarded — a viewport narrower than the strip must not
/// invert the clamp range (that panics).
pub(super) fn clamped_dialog_offset(
    orig: (f32, f32),
    start: (f32, f32),
    now: (f32, f32),
    viewport: (f32, f32),
) -> (f32, f32) {
    let reach_x = (viewport.0 - 160.).max(0.);
    let dx = (orig.0 + now.0 - start.0).round().clamp(-reach_x, reach_x);
    let dy = (orig.1 + now.1 - start.1)
        .round()
        .clamp(-40., (viewport.1 - 120.).max(0.));
    (dx, dy)
}

/// Geometry of the shifted dialog layer: same size as the
/// viewport, origin at the drag offset. The right edge is
/// `viewport_w + dx`, so a card anchored `right: 16` inside
/// it moves horizontally with `dx` (see `tool_dialog_wrap`).
pub(super) fn dialog_layer_geometry(
    offset: (f32, f32),
    viewport: (f32, f32),
) -> (f32, f32, f32, f32) {
    (offset.0, offset.1, viewport.0, viewport.1)
}

impl EditorView {
    /// Close every tool dialog except `keep`. Direct field
    /// writes, not dispatch: this runs inside dispatch and must
    /// never recurse or be blocked by a feature switch.
    pub(super) fn close_all_tool_dialogs(
        &mut self,
        keep: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        // The selection translation card never stacks with a
        // tool dialog.
        self.translate_popup = None;
        let keep = |key: &str| keep == Some(key);
        if !keep("word-goal") {
            self.goal_dialog = false;
        }
        if !keep("quick-capture") {
            self.capture_open = false;
        }
        if !keep("ocr") {
            self.ocr_dialog = None;
        }
        if !keep("mind-map") {
            self.mind_map = None;
        }
        if !keep("graph") {
            self.graph = None;
        }
        if !keep("backlinks") {
            self.backlinks = None;
        }
        if !keep("clipboard") {
            self.clipboard_open = false;
        }
        if !keep("speech") {
            self.speech = None;
        }
        if !keep("pomodoro") {
            self.pomodoro_open = false;
            self.pomodoro_floating = false;
        }
        if !keep("theme-store") && self.theme_store_open {
            // Theme store was missing from exclusivity entirely:
            // its backdrop dispatched CloseToolDialog("theme-store")
            // which closed everything EXCEPT the store, Esc had
            // no branch, and other dialogs stacked over it.
            self.theme_store_open = false;
            self.revert_theme_preview(cx);
        }
        if !keep("collab") {
            self.collab.open = false;
        }
        if !keep("web-clip") {
            self.clip_open = false;
        }
        if !keep("calendar") {
            self.calendar = None;
        }
        if !keep("tags") {
            self.tags_panel = None;
        }
        if !keep("share") {
            self.share_dialog = None;
        }
        if !keep("ai") {
            self.ai_panel = None;
        }
        if !keep("templates") {
            self.templates_panel = None;
        }
        if !keep("full-search") {
            self.full_search_panel = None;
        }
        if !keep("recent") {
            self.recent_open = false;
        }
        if !keep("favorites") {
            self.favorites_open = false;
        }
        if !keep("split") {
            self.split_panel = None;
        }
        if !keep("todo") {
            self.todo_panel = None;
        }
        if !keep("citations") {
            self.cite_panel = None;
        }
        if !keep("image-compress") {
            self.image_panel = None;
        }
        if !keep("packs") {
            self.packs_open = false;
        }
        if !keep("lookup") {
            self.lookup_state = None;
        }
        if !keep("drafts") {
            self.draft_panel = None;
        }
        if !keep("typography") {
            self.typography_open = false;
        }
        if !keep("doc-props") {
            self.doc_props_open = false;
        }
        if !keep("batch") {
            self.batch_open = false;
        }
        if !keep("phrases") {
            self.phrases_open = false;
        }
        if !keep("plus") {
            self.plus_panel = None;
        }
        if !keep("protected") {
            self.protected_panel = None;
        }
        if !keep("find-replace") {
            self.find_replace = None;
        }
    }

    /// Click-outside / Esc close for one dialog key.
    pub(super) fn close_tool_dialog(&mut self, key: &'static str, cx: &mut Context<Self>) {
        // Closing the kept one too: close all, keep none, but
        // only when that dialog is the one addressed — the
        // backdrop belongs to it, and exclusivity means it is
        // the only tool dialog up.
        let _ = key;
        self.close_all_tool_dialogs(None, cx);
    }

    pub(super) fn dialog_drag_begin(&mut self, key: &'static str, x: f32, y: f32) {
        let (dx, dy) = self.dialog_offsets.get(key).copied().unwrap_or((0., 0.));
        self.dialog_drag = Some((key, x, y, dx, dy));
    }

    pub(super) fn dialog_drag_moved(
        &mut self,
        x: f32,
        y: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((key, start_x, start_y, orig_dx, orig_dy)) = self.dialog_drag else {
            return;
        };
        let offset = clamped_dialog_offset(
            (orig_dx, orig_dy),
            (start_x, start_y),
            (x, y),
            (self.viewport_w, self.viewport_h),
        );
        if self.dialog_offsets.get(key).copied() != Some(offset) {
            self.dialog_offsets.insert(key, offset);
            // Coalesce to one repaint per frame like every
            // other drag; per-event notify rebuilt the shell.
            self.queue_drag_frame(window, cx);
        }
    }

    pub(super) fn dialog_drag_end(&mut self) {
        self.dialog_drag = None;
    }

    /// Root wrapper for one tool dialog: a transparent
    /// click-outside backdrop (sibling behind the card, so the
    /// card's own occlude keeps clicks on it from closing) plus
    /// the per-dialog drag offset shifting the whole card.
    /// Full-surface modes （演示/阅读/思维导图画布） do not use
    /// this wrapper.
    pub(super) fn tool_dialog_wrap(
        &self,
        key: &'static str,
        overlay: Option<gpui::AnyElement>,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let overlay = overlay?;
        let offset = self.dialog_offsets.get(key).copied().unwrap_or((0., 0.));
        let (left, top, width, height) =
            dialog_layer_geometry(offset, (self.viewport_w, self.viewport_h));
        Some(
            div()
                .absolute()
                .inset_0()
                .child(
                    div()
                        .id(SharedString::from(format!("tool-dialog-backdrop-{key}")))
                        .absolute()
                        .inset_0()
                        .occlude()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.dispatch(Command::CloseToolDialog(key), window, cx);
                            }),
                        )
                        // Right-click on a modal backdrop must not
                        // bubble to the shell region menu behind it.
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|_, _, _, cx| cx.stop_propagation()),
                        ),
                )
                .child(
                    self.panel_motion(
                        format!("tool-dialog-{key}"),
                        // Shift a full-size box by the drag offset.
                        // This must NOT be `inset_0().left(dx)`: that
                        // keeps `right: 0`, pinning the box's right
                        // edge to the window edge while only its
                        // width changes — and the cards anchor to
                        // `right: 16`, so horizontally they never
                        // moved at all (the "only vertical drag"
                        // bug; vertically the top anchor did move).
                        // A same-size box translated by (dx, dy)
                        // moves right-anchored, left-anchored and
                        // centred cards alike, in any direction.
                        div()
                            .absolute()
                            .left(px(left))
                            .top(px(top))
                            .w(px(width))
                            .h(px(height))
                            .child(overlay),
                        cx,
                    ),
                )
                .into_any_element(),
        )
    }

    // ---- 查找和替换 ----

    pub(super) fn open_find_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editor = self.tab().editor.clone();
        let selection = editor.read(cx).selected_range();
        let in_selection = !selection.is_empty();
        // Prefill the find box with the selection, like Word.
        if in_selection {
            let text = editor.read(cx).value().to_string();
            if let Some(selected) = text.get(selection.clone()) {
                let selected = selected.to_owned();
                if !selected.contains('\n') {
                    self.find_input
                        .clone()
                        .update(cx, |input, cx| input.set_value(selected, window, cx));
                }
            }
        }
        self.find_replace = Some(FindReplaceState {
            in_selection,
            selection,
            current: None,
            note: String::new(),
        });
        self.find_input
            .clone()
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn find_replace_matches(&self, cx: &Context<Self>) -> Vec<Range<usize>> {
        let Some(state) = &self.find_replace else {
            return Vec::new();
        };
        let query = self.find_input.read(cx).value().to_string();
        let text = self.tab().editor.read(cx).value().to_string();
        let scope = if state.in_selection {
            state.selection.clone()
        } else {
            0..text.len()
        };
        find_all_in(&text, &query, scope)
    }

    fn find_replace_select(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let matches = self.find_replace_matches(cx);
        if matches.is_empty() {
            return;
        }
        let index = index % matches.len();
        let range = matches[index].clone();
        if let Some(state) = &mut self.find_replace {
            state.current = Some(index);
        }
        let editor = self.tab().editor.clone();
        editor.update(cx, |editor, cx| {
            editor.set_selected_range(range, cx);
        });
        let _ = window;
        cx.notify();
    }

    pub(super) fn find_replace_nav(
        &mut self,
        delta: i32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let matches = self.find_replace_matches(cx);
        if matches.is_empty() {
            if let Some(state) = &mut self.find_replace {
                state.current = None;
                state.note = t("没有找到").to_owned();
            }
            cx.notify();
            return;
        }
        let current = self.find_replace.as_ref().and_then(|state| state.current);
        let next = match current {
            None if delta >= 0 => 0,
            None => matches.len() - 1,
            Some(index) => (index as i32 + delta).rem_euclid(matches.len() as i32) as usize,
        };
        self.find_replace_select(next, window, cx);
    }

    fn find_replace_apply(
        &mut self,
        new_text: String,
        selection: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tab().session.text() != new_text {
            self.doc_snapshot(true, cx);
        }
        self.tab_mut().session.set_text(&new_text);
        let editor = self.tab().editor.clone();
        editor.update(cx, |editor, cx| {
            editor.set_value(new_text, window, cx);
            editor.set_selected_range(selection, cx);
        });
    }

    pub(super) fn find_replace_one(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let matches = self.find_replace_matches(cx);
        if matches.is_empty() {
            if let Some(state) = &mut self.find_replace {
                state.note = t("没有找到").to_owned();
            }
            cx.notify();
            return;
        }
        let index = self
            .find_replace
            .as_ref()
            .and_then(|state| state.current)
            .filter(|index| *index < matches.len())
            .unwrap_or(0);
        let range = matches[index].clone();
        let replacement = self.replace_input.read(cx).value().to_string();
        let text = self.tab().editor.read(cx).value().to_string();
        let (new_text, cursor) = replace_range(&text, range.clone(), &replacement);
        if let Some(state) = &mut self.find_replace {
            // Keep the captured selection covering the same text.
            let delta = replacement.len() as i32 - (range.end - range.start) as i32;
            if state.in_selection && range.end <= state.selection.end {
                state.selection.end =
                    (state.selection.end as i32 + delta).max(state.selection.start as i32) as usize;
            }
            state.note = t("已替换 1 处").to_owned();
            state.current = Some(index);
        }
        self.find_replace_apply(new_text, cursor..cursor, window, cx);
        // Land on the next match so repeated 替换 walks the doc.
        let remaining = self.find_replace_matches(cx);
        if !remaining.is_empty() {
            let next = index.min(remaining.len() - 1);
            self.find_replace_select(next, window, cx);
        }
        cx.notify();
    }

    pub(super) fn find_replace_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let matches = self.find_replace_matches(cx);
        if matches.is_empty() {
            if let Some(state) = &mut self.find_replace {
                state.note = t("没有找到").to_owned();
            }
            cx.notify();
            return;
        }
        let replacement = self.replace_input.read(cx).value().to_string();
        let text = self.tab().editor.read(cx).value().to_string();
        let (new_text, count, scope_end) = replace_all_in(&text, &matches, &replacement);
        if let Some(state) = &mut self.find_replace {
            if state.in_selection {
                state.selection.end = scope_end;
            }
            state.current = None;
            state.note = tf("已替换 {count} 处", &[("count", count.to_string())]);
        }
        let cursor = self
            .tab()
            .editor
            .read(cx)
            .selected_range()
            .start
            .min(new_text.len());
        self.find_replace_apply(new_text, cursor..cursor, window, cx);
        self.report(tf("已替换 {count} 处", &[("count", count.to_string())]), cx);
        cx.notify();
    }

    pub(super) fn find_replace_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let state = self.find_replace.as_ref()?;
        let in_selection = state.in_selection;
        let note = state.note.clone();
        let matches = self.find_replace_matches(cx);
        let count_label = if self.find_input.read(cx).value().trim().is_empty() {
            t("输入要找的文字").to_owned()
        } else if matches.is_empty() {
            t("没有找到").to_owned()
        } else {
            match state.current {
                Some(index) if index < matches.len() => tf(
                    "第 {current} / {total} 处",
                    &[
                        ("current", (index + 1).to_string()),
                        ("total", matches.len().to_string()),
                    ],
                ),
                _ => tf("共 {total} 处", &[("total", matches.len().to_string())]),
            }
        };
        let scope_button = |id: &'static str,
                            label: &'static str,
                            selected: bool,
                            value: bool,
                            cx: &mut Context<Self>| {
            Button::new(id)
                .small()
                .flex_none()
                .selected(selected)
                .label(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.dispatch(Command::FindReplaceScope(value), window, cx);
                }))
        };
        Some(
            writing::writing_shell(self, "find-replace", 420., cx)
                .child(writing::panel_header(
                    "find-replace-close",
                    t("查找和替换"),
                    gpui_kit_assets::IconName::Search,
                    Command::CloseFindReplace,
                    cx,
                ))
                .child(
                    h_flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(scope_button(
                            "find-scope-selection",
                            t("选中内容"),
                            in_selection,
                            true,
                            cx,
                        ))
                        .child(scope_button(
                            "find-scope-document",
                            t("整篇文档"),
                            !in_selection,
                            false,
                            cx,
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(90.))
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(count_label),
                        ),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(div().w(px(52.)).flex_none().text_sm().child(t("查找")))
                        .child(div().flex_1().min_w_0().child(self.input_menu_wrap(
                            "find",
                            Input::new(&self.find_input).cleanable(true).small(),
                            cx,
                        ))),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(div().w(px(52.)).flex_none().text_sm().child(t("替换为")))
                        .child(div().flex_1().min_w_0().child(self.input_menu_wrap(
                            "replace",
                            Input::new(&self.replace_input).cleanable(true).small(),
                            cx,
                        ))),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_1()
                        .child(
                            Button::new("find-prev")
                                .small()
                                .label(t("上一个"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::FindReplaceNav(-1), window, cx);
                                })),
                        )
                        .child(
                            Button::new("find-next")
                                .small()
                                .label(t("下一个"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::FindReplaceNav(1), window, cx);
                                })),
                        )
                        .child(div().flex_1())
                        .child(
                            Button::new("find-replace-one")
                                .small()
                                .label(t("替换"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::FindReplaceOne, window, cx);
                                })),
                        )
                        .child(
                            Button::new("find-replace-all")
                                .small()
                                .label(t("全部替换"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::FindReplaceAll, window, cx);
                                })),
                        ),
                )
                .when(!note.is_empty(), |this| {
                    this.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(note),
                    )
                })
                .into_any_element(),
        )
    }
}

/// All non-overlapping occurrences of `query` inside `scope`
/// (byte ranges, char-boundary safe). Empty query matches none.
pub(super) fn find_all_in(text: &str, query: &str, scope: Range<usize>) -> Vec<Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    let start = scope.start.min(text.len());
    let end = scope.end.min(text.len()).max(start);
    let Some(haystack) = text.get(start..end) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut offset = 0;
    while let Some(found) = haystack[offset..].find(query) {
        let at = start + offset + found;
        out.push(at..at + query.len());
        offset += found + query.len();
    }
    out
}

/// Replace one range; returns the new text and the cursor just
/// after the replacement.
pub(super) fn replace_range(text: &str, range: Range<usize>, replacement: &str) -> (String, usize) {
    let mut out = String::with_capacity(text.len() + replacement.len());
    out.push_str(&text[..range.start]);
    out.push_str(replacement);
    let cursor = out.len();
    out.push_str(&text[range.end..]);
    (out, cursor)
}

/// Replace every match (ascending, non-overlapping). Returns
/// the new text, how many were replaced, and where the last
/// match's scope end landed (for the captured-selection scope).
pub(super) fn replace_all_in(
    text: &str,
    matches: &[Range<usize>],
    replacement: &str,
) -> (String, usize, usize) {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    let mut scope_end = text.len();
    for range in matches {
        out.push_str(&text[last..range.start]);
        out.push_str(replacement);
        last = range.end;
        scope_end = out.len();
    }
    out.push_str(&text[last..]);
    (out, matches.len(), scope_end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialog_layer_moves_horizontally_with_offset() {
        // Regression for "popups only drag vertically": the
        // layer must keep the viewport size and translate, so
        // its right edge (where cards anchor, `right: 16`)
        // shifts by exactly dx. The old `inset_0().left(dx)`
        // pinned the right edge at the viewport width.
        let viewport = (1280., 800.);
        let (left, top, width, height) = dialog_layer_geometry((-300., 120.), viewport);
        assert_eq!((left, top), (-300., 120.));
        assert_eq!((width, height), viewport);
        assert_eq!(left + width, viewport.0 - 300.);
        let (left, ..) = dialog_layer_geometry((200., 0.), viewport);
        assert_eq!(left + width, viewport.0 + 200.);
    }

    #[test]
    fn dialog_offset_clamps_without_inverting_on_narrow_viewport() {
        // Free movement in any direction within reach.
        assert_eq!(
            clamped_dialog_offset((0., 0.), (500., 400.), (200., 250.), (1280., 800.)),
            (-300., -40.)
        );
        assert_eq!(
            clamped_dialog_offset((-100., 50.), (500., 400.), (700., 600.), (1280., 800.)),
            (100., 250.)
        );
        // Dragged far past every edge: clamped, title reachable.
        assert_eq!(
            clamped_dialog_offset((0., 0.), (0., 0.), (-9999., 9999.), (1280., 800.)),
            (-1120., 680.)
        );
        // Narrower than the reachable strip: no inverted clamp.
        assert_eq!(
            clamped_dialog_offset((0., 0.), (0., 0.), (-500., -500.), (120., 90.)),
            (0., -40.)
        );
    }

    #[test]
    fn colorful_needs_setting_and_remote_switch() {
        assert!(colorful_enabled(true, true));
        assert!(!colorful_enabled(true, false));
        assert!(!colorful_enabled(false, true));
        assert!(!colorful_enabled(false, false));
    }

    #[test]
    fn find_all_respects_scope_and_boundaries() {
        let text = "猫 cat 猫 cat 猫";
        assert_eq!(find_all_in(text, "猫", 0..text.len()).len(), 3);
        // Scope covering only the middle.
        let scope = text.find("cat").unwrap()..text.len();
        assert_eq!(find_all_in(text, "猫", scope).len(), 2);
        assert!(find_all_in(text, "", 0..text.len()).is_empty());
        assert!(find_all_in(text, "狗", 0..text.len()).is_empty());
        // Non-overlapping: "aa" in "aaa" matches once.
        assert_eq!(find_all_in("aaa", "aa", 0..3), vec![0..2]);
    }

    #[test]
    fn replace_one_and_all() {
        let (text, cursor) = replace_range("a 猫 b", 2..5, "狗");
        assert_eq!(text, "a 狗 b");
        assert_eq!(cursor, 5);
        let matches = find_all_in("猫和猫", "猫", 0..9);
        let (text, count, end) = replace_all_in("猫和猫", &matches, "小狗");
        assert_eq!(text, "小狗和小狗");
        assert_eq!(count, 2);
        assert_eq!(end, text.len());
    }
}
