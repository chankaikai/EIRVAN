//! Knowledge tools: mind map, wiki links + backlinks + link graph,
//! in-app clipboard history and read-aloud (Windows SAPI through
//! PowerShell). Pure logic (tree layout, link parsing, graph
//! layout) lives in
//! `eirvan_document::knowledge`; this module is presentation plus
//! vault scanning, and every entry point funnels through `Command`
//! dispatch so the registry switches (`mind_map` / `wiki_links` /
//! `link_graph` / `clipboard_history` / `text_to_speech`)
//! gate menu, ribbon, right-click, shortcuts and tool
//! search alike. Closing any overlay is exempt in dispatch so a
//! remote switch can never trap the user inside one.
//!
//! Boundaries stated in the guide: clipboard history is memory
//! only (never written to disk, gone on exit, password fields are
//! never recorded); notes inside encrypted folders never enter the
//! graph / backlinks / completion scans; read-aloud uses the
//! Windows system voice via a hidden PowerShell SAPI process (no
//! `unsafe`, text passed on stdin, never in a command line).

use super::*;
use eirvan_document::knowledge::{
    ClipboardHistory, MindNode, backlinks, graph_layout, mind_map, normalize_note_name,
    parse_wiki_links, resolve_wiki_target, sapi_rate, speech_chunks, speech_text, wiki_candidates,
    wiki_completion_context,
};
use gpui::{PathBuilder, point};

/// Pan/zoom/drag state shared by the mind-map and graph canvases.
/// Screen = pan + world * zoom, in window coordinates (the canvas
/// fills the whole window under its header bar).
#[derive(Clone)]
pub(super) struct CanvasView {
    pan: (f32, f32),
    zoom: f32,
    drag: Option<CanvasDrag>,
}

#[derive(Clone)]
struct CanvasDrag {
    node: Option<usize>,
    start: (f32, f32),
    orig_pan: (f32, f32),
    orig_node: (f32, f32),
    moved: bool,
}

impl CanvasView {
    pub(super) fn new(pan: (f32, f32)) -> Self {
        Self {
            pan,
            zoom: 1.,
            drag: None,
        }
    }

    fn screen(&self, world: (f32, f32)) -> (f32, f32) {
        (
            self.pan.0 + world.0 * self.zoom,
            self.pan.1 + world.1 * self.zoom,
        )
    }

    pub(super) fn zoom_at(&mut self, at: (f32, f32), factor: f32) {
        let next = (self.zoom * factor).clamp(0.25, 2.5);
        let ratio = next / self.zoom;
        self.pan = (
            at.0 - (at.0 - self.pan.0) * ratio,
            at.1 - (at.1 - self.pan.1) * ratio,
        );
        self.zoom = next;
    }
}

pub(super) struct MindMapState {
    pub(super) title: String,
    pub(super) nodes: Vec<MindNode>,
    pub(super) pos: Vec<(f32, f32)>,
    pub(super) view: CanvasView,
    pub(super) truncated: bool,
}

pub(super) struct GraphState {
    pub(super) labels: Vec<String>,
    pub(super) paths: Vec<Option<PathBuf>>,
    pub(super) current: Option<usize>,
    pub(super) edges: Vec<(usize, usize)>,
    pub(super) pos: Vec<(f32, f32)>,
    pub(super) view: CanvasView,
    pub(super) note: String,
}

pub(super) struct BacklinksState {
    pub(super) target: String,
    /// (path, stem, snippet line)
    pub(super) items: Vec<(PathBuf, String, String)>,
    pub(super) note: String,
}

pub(super) struct WikiComplete {
    pub(super) query: String,
    pub(super) candidates: Vec<String>,
    pub(super) selected: usize,
}

pub(super) struct SpeechState {
    pub(super) rate_percent: i32,
}

/// One note found in the vault scan.
pub(super) struct NoteFile {
    pub(super) stem: String,
    pub(super) rel: String,
    pub(super) path: PathBuf,
}

const NOTE_SCAN_CAP: usize = 1000;
const NOTE_TEXT_CAP: u64 = 1024 * 1024;
const GRAPH_NODE_CAP: usize = 250;

impl EditorView {
    // ---- Vault note scanning ----

    /// Lists vault notes (md/van/txt), skipping `.eirvan` and
    /// encrypted folders entirely (their contents never enter link
    /// scans). Returns (notes, truncated, skipped_encrypted).
    pub(super) fn scan_notes(&self) -> (Vec<NoteFile>, bool, bool) {
        let mut notes = Vec::new();
        let mut truncated = false;
        let mut skipped_encrypted = false;
        let Some(vault) = self.vault.clone() else {
            return (notes, truncated, skipped_encrypted);
        };
        let mut stack = vec![vault.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(read) = std::fs::read_dir(&dir) else {
                continue;
            };
            let mut entries: Vec<PathBuf> = read.flatten().map(|entry| entry.path()).collect();
            entries.sort();
            for path in entries {
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if name == ".eirvan" {
                    continue;
                }
                if path.is_dir() {
                    if eirvan_vault_crypto::is_encrypted(&path) {
                        skipped_encrypted = true;
                        continue;
                    }
                    stack.push(path);
                    continue;
                }
                let is_note = path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| {
                        matches!(
                            ext.to_ascii_lowercase().as_str(),
                            "md" | "markdown" | "van" | "txt" | "text"
                        )
                    });
                if !is_note {
                    continue;
                }
                if notes.len() >= NOTE_SCAN_CAP {
                    truncated = true;
                    continue;
                }
                let stem = path
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_else(|| name.clone());
                let rel = path
                    .strip_prefix(&vault)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                notes.push(NoteFile { stem, rel, path });
            }
        }
        notes.sort_by(|a, b| a.rel.cmp(&b.rel));
        (notes, truncated, skipped_encrypted)
    }

    /// Note text for link scans: an open tab's live text wins over
    /// disk (unsaved links count); `.van` goes through Session so
    /// the packaged document is read, plain text is read directly
    /// with a size cap.
    pub(super) fn note_text(&self, path: &Path) -> Option<String> {
        let key = canonical_key(path);
        if let Some(tab) = self.tabs.iter().find(|tab| {
            tab.session
                .path()
                .is_some_and(|open| canonical_key(open) == key)
        }) {
            return Some(tab.session.text());
        }
        if std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0) > NOTE_TEXT_CAP {
            return None;
        }
        if eirvan_session::is_van(path) {
            Session::open(path).ok().map(|session| session.text())
        } else {
            std::fs::read(path)
                .ok()
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        }
    }

    fn current_stem(&self) -> String {
        self.tab()
            .session
            .path()
            .and_then(Path::file_stem)
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.document_name())
    }

    // ---- Mind map ----

    pub(super) fn open_mind_map(&mut self, cx: &mut Context<Self>) {
        let text = self.tab().session.text();
        let headings = eirvan_document::headings(&text);
        let truncated = headings.len() >= eirvan_document::knowledge::MIND_MAP_MAX_NODES;
        let tuples: Vec<(u8, String, usize)> = headings
            .into_iter()
            .map(|heading| (heading.level, heading.title, heading.offset))
            .collect();
        let title = self.current_stem();
        let nodes = mind_map(&title, &tuples);
        let pos = nodes.iter().map(|node| (node.x, node.y)).collect();
        // Centre the root vertically in the window.
        let pan = (90., (self.viewport_h / 2.).max(160.));
        self.mind_map = Some(MindMapState {
            title,
            nodes,
            pos,
            view: CanvasView::new(pan),
            truncated,
        });
        cx.notify();
    }

    fn mind_map_node_at(&self, at: (f32, f32)) -> Option<usize> {
        let state = self.mind_map.as_ref()?;
        node_at(&state.view, &state.pos, at, MIND_NODE_W, MIND_NODE_H)
    }

    pub(super) fn mind_map_down(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        let node = self.mind_map_node_at((x, y));
        if let Some(state) = &mut self.mind_map {
            state.view.drag = Some(CanvasDrag {
                node,
                start: (x, y),
                orig_pan: state.view.pan,
                orig_node: node.map(|index| state.pos[index]).unwrap_or((0., 0.)),
                moved: false,
            });
        }
        cx.notify();
    }

    pub(super) fn mind_map_move(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.mind_map {
            canvas_drag_move(&mut state.view, &mut state.pos, (x, y));
        }
        cx.notify();
    }

    pub(super) fn mind_map_up(
        &mut self,
        x: f32,
        y: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let click = self.mind_map.as_mut().and_then(|state| {
            let drag = state.view.drag.take()?;
            (!drag.moved).then_some(drag.node).flatten()
        });
        let _ = (x, y);
        if let Some(index) = click {
            self.dispatch(Command::MindMapJump(index), window, cx);
        }
        cx.notify();
    }

    pub(super) fn mind_map_jump(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(node) = self
            .mind_map
            .as_ref()
            .and_then(|state| state.nodes.get(index).cloned())
        else {
            return;
        };
        self.mind_map = None;
        let Some(offset) = node.offset else {
            cx.notify();
            return;
        };
        self.jump_to_offset(offset, window, cx);
        self.report(tf("已跳到「{title}」", &[("title", node.title)]), cx);
    }

    /// Jumps to a byte offset in the active document: preview mode
    /// puts the preview caret in that paragraph (like the
    /// outline), source mode
    /// places the cursor on the heading line.
    fn jump_to_offset(&mut self, offset: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.folder_active = false;
        self.leave_settings(cx);
        if !self.guide_floating {
            self.guide_open = false;
        }
        self.plugin_panel = None;
        self.reveal_document_panel(window, cx);
        // Block index containing the offset (blocks concatenate to
        // the full source).
        let mut at = 0usize;
        let mut block_index = 0usize;
        let mut block_start = 0usize;
        for (index, block) in self.tab().session.blocks().iter().enumerate() {
            block_index = index;
            block_start = at;
            if offset < at + block.text.len() {
                break;
            }
            at += block.text.len();
        }
        if self.tab().mode == Mode::Preview
            && self.feature("preview_edit", cx)
            && self.feature("preview", cx)
        {
            self.start_block_edit(
                block_index,
                Some(offset.saturating_sub(block_start)),
                window,
                cx,
            );
        } else {
            self.tab_mut().mode = Mode::Source;
            let editor = self.tab().editor.clone();
            let end = editor.read(cx).value().len();
            let offset = offset.min(end);
            editor.update(cx, |editor, cx| {
                editor.set_selected_range(offset..offset, cx);
                editor.focus(window, cx);
            });
        }
        cx.notify();
    }

    pub(super) fn mind_map_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let state = self.mind_map.as_ref()?;
        let edges: Vec<((f32, f32), (f32, f32))> = state
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(index, node)| {
                node.parent.map(|parent| {
                    (
                        state.view.screen(state.pos[parent]),
                        state.view.screen(state.pos[index]),
                    )
                })
            })
            .collect();
        let line_color = cx.theme().muted_foreground.opacity(0.8);
        let mut root = canvas_overlay(cx);
        root = root.child(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                        this.dispatch(
                            Command::MindMapDown(
                                event.position.x.as_f32(),
                                event.position.y.as_f32(),
                            ),
                            window,
                            cx,
                        );
                    }),
                )
                .on_mouse_move(
                    cx.listener(|this, event: &gpui::MouseMoveEvent, window, cx| {
                        if event.pressed_button == Some(MouseButton::Left) {
                            this.dispatch(
                                Command::MindMapMove(
                                    event.position.x.as_f32(),
                                    event.position.y.as_f32(),
                                ),
                                window,
                                cx,
                            );
                        }
                    }),
                )
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, event: &gpui::MouseUpEvent, window, cx| {
                        this.dispatch(
                            Command::MindMapUp(
                                event.position.x.as_f32(),
                                event.position.y.as_f32(),
                            ),
                            window,
                            cx,
                        );
                    }),
                )
                .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, window, cx| {
                    cx.stop_propagation();
                    window.prevent_default();
                    let factor = scroll_zoom_factor(event);
                    if factor != 1. {
                        this.dispatch(
                            Command::MindMapZoom(
                                event.position.x.as_f32(),
                                event.position.y.as_f32(),
                                factor,
                            ),
                            window,
                            cx,
                        );
                    }
                }))
                .child(edge_canvas(edges, line_color, true)),
        );
        for (index, node) in state.nodes.iter().enumerate() {
            let (sx, sy) = state.view.screen(state.pos[index]);
            let zoom = state.view.zoom;
            let root_node = index == 0;
            root = root.child(
                div()
                    .absolute()
                    .left(px(sx - MIND_NODE_W * zoom / 2.))
                    .top(px(sy - MIND_NODE_H * zoom / 2.))
                    .w(px(MIND_NODE_W * zoom))
                    .h(px(MIND_NODE_H * zoom))
                    .px_2()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(design::radius::CARD))
                    .border_1()
                    .border_color(if root_node {
                        cx.theme().primary
                    } else {
                        cx.theme().border
                    })
                    .bg(if root_node {
                        cx.theme().primary.opacity(0.16)
                    } else {
                        cx.theme().popover
                    })
                    .shadow_sm()
                    .child(
                        div()
                            .text_xs()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(node.title.clone()),
                    ),
            );
        }
        let hint = if state.nodes.len() <= 1 {
            t("当前文档没有标题。用 # 到 ###### 写标题后，导图会按层级展开。")
        } else if state.truncated {
            t(
                "标题太多，导图只画前 500 个节点。拖动节点或空白平移，滚轮缩放，点节点跳到对应段落，Esc 关闭。",
            )
        } else {
            t("拖动节点或空白平移，滚轮缩放，点节点跳到对应段落，Esc 关闭。")
        };
        Some(
            root.child(canvas_hint(hint, cx))
                .child(canvas_header(
                    t("思维导图"),
                    &state.title,
                    Command::CloseMindMap,
                    Command::MindMapResetView,
                    cx,
                ))
                .into_any_element(),
        )
    }

    // ---- Wiki links ----

    /// Refreshes the `[[` completion popup (Obsidian logic:
    /// typing `[[` opens note-name candidates, fuzzy-filtered as
    /// you type, ↑↓/Enter or click to insert `[[name]]`). Works
    /// in both surfaces: source editor caret, and preview focus
    /// paragraph (caret mapped into the hidden source). Called
    /// on text changes; candidates come from a short-lived cache
    /// of vault note names.
    pub(super) fn update_wiki_completion(&mut self, cx: &mut Context<Self>) {
        self.capture_caret_cache(cx);
        if !self.feature("wiki_links", cx) {
            self.wiki_complete = None;
            return;
        }
        let (text, cursor) = if self.tab().preview_editing.is_some() {
            let Some(markup) = self.preview_markup.as_ref() else {
                self.wiki_complete = None;
                return;
            };
            let caret = self.block_editor.read(cx).selected_range().end;
            (
                markup.source().to_owned(),
                markup.display_to_source_insertion(caret),
            )
        } else {
            let editor = self.tab().editor.clone();
            (
                editor.read(cx).value().to_string(),
                editor.read(cx).selected_range().end,
            )
        };
        let Some((_, query)) = wiki_completion_context(&text, cursor) else {
            self.wiki_complete = None;
            self.wiki_suppressed = false;
            return;
        };
        if self.wiki_suppressed {
            // Esc dismissed this context; typing more must not
            // reopen it until the `[[…` context ends.
            self.wiki_complete = None;
            return;
        }
        let names = self.wiki_note_names();
        let candidates = wiki_candidates(&query, &names, 8);
        // A changed query re-ranks candidates: keeping the old
        // index made Enter pick a non-best match.
        let selected = match &self.wiki_complete {
            Some(held) if held.query == query => {
                held.selected.min(candidates.len().saturating_sub(1))
            }
            _ => 0,
        };
        self.wiki_complete = Some(WikiComplete {
            query,
            candidates,
            selected,
        });
    }

    /// Capture-phase keys for the wiki candidate menu (same
    /// contract as code completion): navigation/confirm/dismiss
    /// only, typing passes through and re-filters.
    pub(super) fn wiki_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.wiki_complete.is_none() {
            return false;
        }
        let modifiers = event.keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform {
            return false;
        }
        match event.keystroke.key.as_str() {
            "down" | "up" => {
                let delta: isize = if event.keystroke.key == "down" { 1 } else { -1 };
                if let Some(complete) = &mut self.wiki_complete
                    && !complete.candidates.is_empty()
                {
                    let len = complete.candidates.len() as isize;
                    complete.selected =
                        (complete.selected as isize + delta).rem_euclid(len) as usize;
                }
                cx.notify();
                true
            }
            "enter" | "tab" => {
                let name = self
                    .wiki_complete
                    .as_ref()
                    .and_then(|complete| complete.candidates.get(complete.selected).cloned());
                match name {
                    Some(name) => {
                        self.dispatch(Command::WikiCompletePick(name), window, cx);
                        true
                    }
                    None => false,
                }
            }
            "escape" => {
                self.dispatch(Command::CloseWikiComplete, window, cx);
                true
            }
            // Caret moves away: close (without suppressing a
            // later re-entry) and let the key through. Before,
            // the popup stayed and a later Enter inserted a
            // link at the new caret.
            "left" | "right" | "home" | "end" | "pageup" | "pagedown" => {
                self.wiki_complete = None;
                cx.notify();
                false
            }
            _ => false,
        }
    }

    fn wiki_note_names(&mut self) -> Vec<String> {
        let fresh = self
            .wiki_names_cache
            .as_ref()
            .is_some_and(|(at, _)| at.elapsed() < Duration::from_secs(5));
        if !fresh {
            let (notes, _, _) = self.scan_notes();
            let mut names: Vec<String> = notes.into_iter().map(|note| note.stem).collect();
            // Open tabs outside the vault are linkable too.
            for tab in &self.tabs {
                if let Some(stem) = tab
                    .session
                    .path()
                    .and_then(Path::file_stem)
                    .map(|stem| stem.to_string_lossy().into_owned())
                    && !names.contains(&stem)
                {
                    names.push(stem);
                }
            }
            self.wiki_names_cache = Some((std::time::Instant::now(), names));
        }
        self.wiki_names_cache
            .as_ref()
            .map(|(_, names)| names.clone())
            .unwrap_or_default()
    }

    pub(super) fn insert_wiki_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.folder_active {
            self.report(t("先打开一个文档再插入双向链接"), cx);
            return;
        }
        if self.tab().preview_editing.is_some() {
            // WYSIWYG + Obsidian logic: insert an EMPTY link
            // `[[]]` into the hidden source, caret inside it,
            // candidate menu open — no placeholder word ever
            // shows as document text; typing the name fuzzy-
            // filters candidates.
            let Some(markup) = self.preview_markup.as_ref() else {
                return;
            };
            let source = markup.source().to_owned();
            let display_range = self.block_editor.read(cx).selected_range();
            let range = markup.display_range_to_source(display_range);
            // Selected text becomes the link target (Obsidian:
            // selecting text then [[ wraps it).
            let selected = source[range.clone()].to_owned();
            let inserted = format!("[[{selected}]]");
            let mut next = String::with_capacity(source.len() + inserted.len());
            next.push_str(&source[..range.start]);
            next.push_str(&inserted);
            next.push_str(&source[range.end..]);
            let selection = range.start + 2 + selected.len()..range.start + 2 + selected.len();
            let markup = super::wysiwyg::HiddenMarkup::parse(&next);
            let display = markup.display().to_owned();
            let display_selection =
                markup.source_to_display(selection.start)..markup.source_to_display(selection.end);
            self.preview_markup = Some(markup);
            let editor = self.block_editor.clone();
            editor.update(cx, |editor, cx| {
                editor.set_value(display, window, cx);
                editor.set_selected_range(display_selection, cx);
                editor.focus(window, cx);
            });
            self.apply_block_source(&next, selection.end, window, cx);
            self.update_wiki_completion(cx);
            cx.notify();
            return;
        }
        self.insert_into_editor("[[]]", Some(2), window, cx);
        self.update_wiki_completion(cx);
        cx.notify();
    }

    pub(super) fn wiki_complete_pick(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tab().preview_editing.is_some() {
            let Some(markup) = self.preview_markup.as_ref() else {
                self.wiki_complete = None;
                return;
            };
            let text = markup.source().to_owned();
            let caret = self.block_editor.read(cx).selected_range().end;
            let cursor = markup.display_to_source_insertion(caret);
            let Some((open, _)) = wiki_completion_context(&text, cursor) else {
                self.wiki_complete = None;
                cx.notify();
                return;
            };
            let mut end = cursor;
            if text[end..].starts_with("]]") {
                end += 2;
            }
            let inserted = format!("[[{name}]]");
            let mut next = String::with_capacity(text.len() + inserted.len());
            next.push_str(&text[..open]);
            next.push_str(&inserted);
            next.push_str(&text[end..]);
            let after = open + inserted.len();
            let markup = super::wysiwyg::HiddenMarkup::parse(&next);
            let display = markup.display().to_owned();
            let display_caret = markup.source_to_display(after.min(next.len()));
            self.preview_markup = Some(markup);
            let editor = self.block_editor.clone();
            editor.update(cx, |editor, cx| {
                editor.set_value(display, window, cx);
                editor.set_selected_range(display_caret..display_caret, cx);
                editor.focus(window, cx);
            });
            self.wiki_complete = None;
            self.apply_block_source(&next, after, window, cx);
            cx.notify();
            return;
        }
        let editor = self.tab().editor.clone();
        let text = editor.read(cx).value().to_string();
        let cursor = editor.read(cx).selected_range().end;
        let Some((open, _)) = wiki_completion_context(&text, cursor) else {
            self.wiki_complete = None;
            cx.notify();
            return;
        };
        // Replace `[[query` (and a closing `]]` the insert command
        // may have left right after the cursor) with `[[name]]`.
        let mut end = cursor;
        if text[end..].starts_with("]]") {
            end += 2;
        }
        let inserted = format!("[[{name}]]");
        let mut next = String::with_capacity(text.len() + inserted.len());
        next.push_str(&text[..open]);
        next.push_str(&inserted);
        next.push_str(&text[end..]);
        let after = open + inserted.len();
        editor.update(cx, |editor, cx| {
            editor.set_value(next, window, cx);
            editor.set_selected_range(after..after, cx);
            editor.focus(window, cx);
        });
        self.wiki_complete = None;
        cx.notify();
    }

    /// Opens the note a wiki link points at. Missing notes offer to
    /// create the file in the vault root (Obsidian-style), never
    /// silently.
    pub(super) fn open_wiki_target(
        &mut self,
        target: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (notes, _, _) = self.scan_notes();
        let pairs: Vec<(String, String)> = notes
            .iter()
            .map(|note| (note.stem.clone(), note.rel.clone()))
            .collect();
        if let Some(index) = resolve_wiki_target(&target, &pairs) {
            let path = notes[index].path.clone();
            self.open_path(&path, window, cx);
            return;
        }
        // An already-open tab outside the vault can match too.
        let wanted = normalize_note_name(&target);
        if let Some(index) = self.tabs.iter().position(|tab| {
            tab.session
                .path()
                .and_then(Path::file_stem)
                .is_some_and(|stem| normalize_note_name(&stem.to_string_lossy()) == wanted)
        }) {
            self.activate_tab(index, window, cx);
            return;
        }
        let Some(vault) = self.vault.clone() else {
            self.report(
                tf(
                    "找不到笔记「{target}」。先打开仓库文件夹，双向链接才能在仓库里找笔记。",
                    &[("target", target)],
                ),
                cx,
            );
            return;
        };
        let stem = target
            .rsplit('/')
            .next()
            .unwrap_or(&target)
            .trim()
            .to_owned();
        let answer = window.prompt(
            PromptLevel::Info,
            &tf("笔记「{stem}」还不存在", &[("stem", stem.clone())]),
            Some(t("要在仓库根目录新建这个笔记并打开吗？")),
            &[t("新建并打开"), t("取消")],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await.unwrap_or(1) != 0 {
                return;
            }
            this.update_in(cx, |this, window, cx| {
                let path = vault.join(format!("{stem}.md"));
                if !path.exists()
                    && let Err(error) = std::fs::write(&path, format!("# {stem}\n"))
                {
                    this.report(
                        tf("新建笔记失败：{error}", &[("error", error.to_string())]),
                        cx,
                    );
                    return;
                }
                this.wiki_names_cache = None;
                this.open_path(&path, window, cx);
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn wiki_complete_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let complete = self.wiki_complete.as_ref()?;
        // Anchored under the caret, flipped/clamped to the
        // viewport — not fixed to the bottom-left corner.
        // Width clamped for narrow windows; height counts
        // the empty-state row too and matches the candidate
        // row height so flipping is honest.
        let width = 320_f32.min((self.viewport_w - 16.).max(220.));
        let height = 64. + complete.candidates.len().max(1) as f32 * 34.;
        let (left, top) = self.caret_popup_anchor(width, height, cx);
        let mut panel = v_flex()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(width))
            .gap_0p5()
            .p_2()
            .rounded(px(design::radius::PANEL))
            .border_1()
            .border_color(cx.theme().border.opacity(design::hairline::SHELL))
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .shadow_md()
            .occlude()
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(gpui_component::Icon::new(gpui_kit_assets::IconName::Link2).small())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                            this.dispatch(
                                Command::DialogDragBegin(
                                    "backlinks",
                                    event.position.x.as_f32(),
                                    event.position.y.as_f32(),
                                ),
                                window,
                                cx,
                            );
                        }),
                    )
                    .child(div().text_xs().child(tf(
                        "双向链接：[[{query}（↑↓ 选择 · Enter 插入）",
                        &[("query", complete.query.clone())],
                    )))
                    .child(div().flex_1())
                    .child(
                        Button::new("wiki-complete-close")
                            .ghost()
                            .xsmall()
                            .icon(gpui_kit_assets::IconName::Close)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _: &gpui::MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.dispatch(Command::CloseWikiComplete, window, cx);
                                }),
                            ),
                    ),
            );
        if complete.candidates.is_empty() {
            panel = panel.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(
                        "仓库里没有匹配的笔记。继续输入名字，写完 ]] 后点链接可新建。",
                    )),
            );
        }
        for (index, name) in complete.candidates.iter().enumerate() {
            let name = name.clone();
            let selected = index == complete.selected;
            panel = panel.child(
                Button::new(("wiki-candidate", index))
                    .ghost()
                    .small()
                    .when(selected, |this| this.primary())
                    .label(name.clone())
                    .on_mouse_move(cx.listener(
                        move |this, _: &gpui::MouseMoveEvent, window, cx| {
                            if this
                                .wiki_complete
                                .as_ref()
                                .is_some_and(|complete| complete.selected != index)
                            {
                                this.dispatch(Command::WikiCompleteSelect(index), window, cx);
                            }
                        },
                    ))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            window.prevent_default();
                            this.dispatch(Command::WikiCompletePick(name.clone()), window, cx);
                        }),
                    ),
            );
        }
        Some(panel.into_any_element())
    }

    // ---- Backlinks ----

    pub(super) fn open_backlinks(&mut self, cx: &mut Context<Self>) {
        let target = self.current_stem();
        let (notes, truncated, skipped_encrypted) = self.scan_notes();
        let mut docs: Vec<(String, String)> = Vec::new();
        let mut paths: Vec<PathBuf> = Vec::new();
        for note in &notes {
            if let Some(text) = self.note_text(&note.path) {
                docs.push((note.stem.clone(), text));
                paths.push(note.path.clone());
            }
        }
        // Open tabs outside the vault count as link sources too.
        for tab in &self.tabs {
            if let Some(path) = tab.session.path()
                && !paths
                    .iter()
                    .any(|held| canonical_key(held) == canonical_key(path))
            {
                docs.push((self.tab_stem_of(tab), tab.session.text()));
                paths.push(path.to_owned());
            }
        }
        let items: Vec<(PathBuf, String, String)> = backlinks(&target, &docs)
            .into_iter()
            .map(|(index, snippet)| (paths[index].clone(), docs[index].0.clone(), snippet))
            .collect();
        let mut note = String::new();
        if self.vault.is_none() {
            note = t("还没有打开仓库，只统计了已打开的标签页。").to_owned();
        }
        if truncated {
            note.push_str(t(" 仓库笔记超过 1000 篇，只统计了前 1000 篇。"));
        }
        if skipped_encrypted {
            note.push_str(t(" 加密文件夹里的笔记不参与统计。"));
        }
        self.backlinks = Some(BacklinksState {
            target,
            items,
            note,
        });
        cx.notify();
    }

    fn tab_stem_of(&self, tab: &Tab) -> String {
        tab.session
            .path()
            .and_then(Path::file_stem)
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| tab.name())
    }

    pub(super) fn backlinks_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let state = self.backlinks.as_ref()?;
        let mut panel = v_flex()
            .absolute()
            .top(px(64.))
            .right(px(16.))
            .w(px(360.))
            .max_h(px((self.viewport_h - 110.).max(200.)))
            .gap_2()
            .p_4()
            .rounded(px(design::radius::PANEL))
            .border_1()
            .border_color(cx.theme().border.opacity(design::hairline::SHELL))
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .shadow_lg()
            .occlude()
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(gpui_component::Icon::new(gpui_kit_assets::IconName::Link2).small())
                    .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(tf(
                        "反向链接：{target}",
                        &[("target", state.target.clone())],
                    )))
                    .child(div().flex_1())
                    .child(
                        Button::new("backlinks-close")
                            .ghost()
                            .xsmall()
                            .icon(gpui_kit_assets::IconName::Close)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::CloseBacklinks, window, cx);
                            })),
                    ),
            );
        if state.items.is_empty() {
            panel = panel.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(
                        "还没有笔记链接到这里。在别的笔记里写 [[本笔记名]] 就会出现在这里。",
                    )),
            );
        }
        let mut list = v_flex()
            .id("backlinks-list")
            .gap_1()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        for (index, (path, stem, snippet)) in state.items.iter().enumerate() {
            let path = path.clone();
            list = list.child(
                v_flex()
                    .id(("backlink", index))
                    .gap_0p5()
                    .p_2()
                    .rounded(px(design::radius::ROW))
                    .border_1()
                    .border_color(cx.theme().border.opacity(design::hairline::SHELL))
                    .hover(|style| style.bg(cx.theme().muted.opacity(0.55)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.dispatch(Command::BacklinkOpen(path.clone()), window, cx);
                        }),
                    )
                    .child(div().text_sm().child(stem.clone()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(snippet.clone()),
                    ),
            );
        }
        panel = panel.child(list);
        if !state.note.is_empty() {
            panel = panel.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(state.note.clone()),
            );
        }
        Some(panel.into_any_element())
    }

    // ---- Link graph ----

    pub(super) fn open_graph(&mut self, cx: &mut Context<Self>) {
        let (notes, truncated, skipped_encrypted) = self.scan_notes();
        let pairs: Vec<(String, String)> = notes
            .iter()
            .map(|note| (note.stem.clone(), note.rel.clone()))
            .collect();
        let mut labels: Vec<String> = notes.iter().map(|note| note.stem.clone()).collect();
        let mut paths: Vec<Option<PathBuf>> =
            notes.iter().map(|note| Some(note.path.clone())).collect();
        // Open tabs outside the vault join as nodes.
        for tab in &self.tabs {
            if let Some(path) = tab.session.path()
                && !paths
                    .iter()
                    .flatten()
                    .any(|held| canonical_key(held) == canonical_key(path))
            {
                labels.push(self.tab_stem_of(tab));
                paths.push(Some(path.to_owned()));
            }
        }
        let mut edges: Vec<(usize, usize)> = Vec::new();
        let mut ghost_at: HashMap<String, usize> = HashMap::new();
        let sources: Vec<(usize, String)> = paths
            .iter()
            .enumerate()
            .filter_map(|(index, path)| {
                path.as_ref()
                    .and_then(|path| self.note_text(path))
                    .map(|text| (index, text))
            })
            .collect();
        for (from, text) in &sources {
            for link in parse_wiki_links(text) {
                let to = match resolve_wiki_target(&link.target, &pairs) {
                    Some(index) => Some(index),
                    None => {
                        let key = normalize_note_name(&link.target);
                        if let Some(&held) = ghost_at.get(&key) {
                            Some(held)
                        } else if labels.len() < GRAPH_NODE_CAP {
                            labels.push(link.target.clone());
                            paths.push(None);
                            ghost_at.insert(key, labels.len() - 1);
                            Some(labels.len() - 1)
                        } else {
                            None
                        }
                    }
                };
                if let Some(to) = to
                    && to != *from
                    && !edges.contains(&(*from, to))
                {
                    edges.push((*from, to));
                }
            }
        }
        let capped = labels.len() > GRAPH_NODE_CAP;
        if capped {
            labels.truncate(GRAPH_NODE_CAP);
            paths.truncate(GRAPH_NODE_CAP);
            edges.retain(|(a, b)| *a < GRAPH_NODE_CAP && *b < GRAPH_NODE_CAP);
        }
        let pos = graph_layout(labels.len(), &edges);
        let current_path = self.tab().session.path().map(Path::to_owned);
        let current = current_path.and_then(|current| {
            paths.iter().position(|path| {
                path.as_ref()
                    .is_some_and(|path| canonical_key(path) == canonical_key(&current))
            })
        });
        let mut note = String::new();
        if self.vault.is_none() {
            note = t("还没有打开仓库，图谱只包含已打开的标签页和它们链接的目标。").to_owned();
        }
        if truncated || capped {
            note.push_str(t(" 笔记较多，图谱最多画 250 个节点。"));
        }
        if skipped_encrypted {
            note.push_str(t(" 加密文件夹里的笔记不进图谱。"));
        }
        let pan = (self.viewport_w / 2., self.viewport_h / 2.);
        self.graph = Some(GraphState {
            labels,
            paths,
            current,
            edges,
            pos,
            view: CanvasView::new(pan),
            note,
        });
        cx.notify();
    }

    fn graph_node_at(&self, at: (f32, f32)) -> Option<usize> {
        let state = self.graph.as_ref()?;
        node_at(&state.view, &state.pos, at, GRAPH_NODE_W, GRAPH_NODE_H)
    }

    pub(super) fn graph_down(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        let node = self.graph_node_at((x, y));
        if let Some(state) = &mut self.graph {
            state.view.drag = Some(CanvasDrag {
                node,
                start: (x, y),
                orig_pan: state.view.pan,
                orig_node: node.map(|index| state.pos[index]).unwrap_or((0., 0.)),
                moved: false,
            });
        }
        cx.notify();
    }

    pub(super) fn graph_move(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.graph {
            canvas_drag_move(&mut state.view, &mut state.pos, (x, y));
        }
        cx.notify();
    }

    pub(super) fn graph_up(
        &mut self,
        _x: f32,
        _y: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let click = self.graph.as_mut().and_then(|state| {
            let drag = state.view.drag.take()?;
            (!drag.moved).then_some(drag.node).flatten()
        });
        if let Some(index) = click {
            self.dispatch(Command::GraphOpenNote(index), window, cx);
        }
        cx.notify();
    }

    pub(super) fn graph_open_note(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = &self.graph else {
            return;
        };
        let Some(label) = state.labels.get(index).cloned() else {
            return;
        };
        match state.paths.get(index).cloned().flatten() {
            Some(path) => {
                self.graph = None;
                self.open_path(&path, window, cx);
            }
            None => {
                // Ghost node: a linked-but-missing note; offer the
                // same create flow as clicking the link itself.
                self.graph = None;
                self.dispatch(Command::WikiLinkOpen(label), window, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn graph_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let state = self.graph.as_ref()?;
        let edges: Vec<((f32, f32), (f32, f32))> = state
            .edges
            .iter()
            .map(|(a, b)| {
                (
                    state.view.screen(state.pos[*a]),
                    state.view.screen(state.pos[*b]),
                )
            })
            .collect();
        let line_color = cx.theme().muted_foreground.opacity(0.65);
        let mut root = canvas_overlay(cx);
        root = root.child(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                        this.dispatch(
                            Command::GraphDown(
                                event.position.x.as_f32(),
                                event.position.y.as_f32(),
                            ),
                            window,
                            cx,
                        );
                    }),
                )
                .on_mouse_move(
                    cx.listener(|this, event: &gpui::MouseMoveEvent, window, cx| {
                        if event.pressed_button == Some(MouseButton::Left) {
                            this.dispatch(
                                Command::GraphMove(
                                    event.position.x.as_f32(),
                                    event.position.y.as_f32(),
                                ),
                                window,
                                cx,
                            );
                        }
                    }),
                )
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, event: &gpui::MouseUpEvent, window, cx| {
                        this.dispatch(
                            Command::GraphUp(event.position.x.as_f32(), event.position.y.as_f32()),
                            window,
                            cx,
                        );
                    }),
                )
                .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, window, cx| {
                    cx.stop_propagation();
                    window.prevent_default();
                    let factor = scroll_zoom_factor(event);
                    if factor != 1. {
                        this.dispatch(
                            Command::GraphZoom(
                                event.position.x.as_f32(),
                                event.position.y.as_f32(),
                                factor,
                            ),
                            window,
                            cx,
                        );
                    }
                }))
                .child(edge_canvas(edges, line_color, false)),
        );
        for (index, label) in state.labels.iter().enumerate() {
            let (sx, sy) = state.view.screen(state.pos[index]);
            let zoom = state.view.zoom;
            let ghost = state.paths[index].is_none();
            let current = state.current == Some(index);
            root = root.child(
                div()
                    .absolute()
                    .left(px(sx - GRAPH_NODE_W * zoom / 2.))
                    .top(px(sy - GRAPH_NODE_H * zoom / 2.))
                    .w(px(GRAPH_NODE_W * zoom))
                    .h(px(GRAPH_NODE_H * zoom))
                    .px_2()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_1()
                    .border_color(if current {
                        cx.theme().primary
                    } else if ghost {
                        cx.theme().muted_foreground.opacity(0.6)
                    } else {
                        cx.theme().border
                    })
                    .bg(if current {
                        cx.theme().primary.opacity(0.18)
                    } else {
                        cx.theme().popover.opacity(if ghost { 0.55 } else { 1. })
                    })
                    .shadow_sm()
                    .child(
                        div()
                            .text_xs()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_color(if ghost {
                                cx.theme().muted_foreground
                            } else {
                                cx.theme().foreground
                            })
                            .child(if ghost {
                                tf("{label}（未创建）", &[("label", label.clone())])
                            } else {
                                label.clone()
                            }),
                    ),
            );
        }
        let hint = if state.labels.is_empty() {
            t("仓库里还没有笔记。写几篇并用 [[笔记名]] 互相链接，图谱就会长出来。")
        } else {
            t(
                "拖动节点或空白平移，滚轮缩放，点笔记打开它，半透明的是被链接但还没创建的笔记，Esc 关闭。",
            )
        };
        let mut root = root.child(canvas_hint(hint, cx));
        if !state.note.is_empty() {
            root = root.child(canvas_note(&state.note, cx));
        }
        Some(
            root.child(canvas_header(
                t("图谱视图"),
                &tf(
                    "{count} 篇笔记",
                    &[("count", state.labels.len().to_string())],
                ),
                Command::CloseGraph,
                Command::GraphResetView,
                cx,
            ))
            .into_any_element(),
        )
    }

    // ---- Clipboard history ----

    /// Records a copy/cut made inside the app. Password fields are
    /// never recorded (the caller excludes them).
    pub(super) fn record_clipboard(&self, text: &str, cx: &App) {
        if self.feature("clipboard_history", cx) {
            self.shared.clipboard_history.borrow_mut().push(text);
        }
    }

    pub(super) fn open_clipboard_history(&mut self, cx: &mut Context<Self>) {
        // Pick up whatever the system clipboard currently holds, so
        // a plain Ctrl+C in the editor (handled by the component,
        // not dispatch) still lands in history when the panel opens.
        if let Some(item) = cx.read_from_clipboard()
            && let Some(text) = item.text()
        {
            self.record_clipboard(&text, cx);
        }
        self.clipboard_open = true;
        cx.notify();
    }

    pub(super) fn clipboard_paste(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self
            .shared
            .clipboard_history
            .borrow()
            .items()
            .get(index)
            .cloned();
        let Some(text) = text else {
            return;
        };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
        self.clipboard_open = false;
        if self.folder_active {
            self.report(t("已复制到系统剪贴板，打开文档后可粘贴"), cx);
            return;
        }
        self.insert_into_editor(&text, None, window, cx);
        self.report(t("已粘贴"), cx);
    }

    pub(super) fn clipboard_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.clipboard_open {
            return None;
        }
        let items: Vec<String> = self.shared.clipboard_history.borrow().items().to_vec();
        let mut panel = v_flex()
            .absolute()
            .top(px(64.))
            .right(px(16.))
            .w(px(380.))
            .max_h(px((self.viewport_h - 110.).max(220.)))
            .gap_2()
            .p_4()
            .rounded(px(design::radius::PANEL))
            .border_1()
            .border_color(cx.theme().border.opacity(design::hairline::SHELL))
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .shadow_lg()
            .occlude()
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                            this.dispatch(
                                Command::DialogDragBegin(
                                    "clipboard",
                                    event.position.x.as_f32(),
                                    event.position.y.as_f32(),
                                ),
                                window,
                                cx,
                            );
                        }),
                    )
                    .child(
                        gpui_component::Icon::new(gpui_kit_assets::IconName::ClipboardList)
                            .small(),
                    )
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(t("剪贴板历史")),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("clipboard-clear")
                            .ghost()
                            .xsmall()
                            .danger()
                            .label(t("清空"))
                            .disabled(items.is_empty())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::ClipboardClear, window, cx);
                            })),
                    )
                    .child(
                        Button::new("clipboard-close")
                            .ghost()
                            .xsmall()
                            .icon(gpui_kit_assets::IconName::Close)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::CloseClipboardHistory, window, cx);
                            })),
                    ),
            )
            .child(div().text_xs().text_color(cx.theme().muted_foreground).child(t(
                "只记录在本应用里复制/剪切的文字，只存在内存里、不写硬盘，关掉软件就清空；密码框里的内容不会记录。点一条粘贴到光标处。",
            )));
        if items.is_empty() {
            panel = panel.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(
                        "还没有复制记录。在文档里选中文字复制一次，这里就会出现。",
                    )),
            );
        }
        let mut list = v_flex()
            .id("clipboard-list")
            .gap_1()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        for (index, item) in items.iter().enumerate() {
            let preview: String = item
                .lines()
                .take(2)
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(90)
                .collect();
            list = list.child(
                h_flex()
                    .id(("clipboard-item", index))
                    .items_start()
                    .gap_1()
                    .p_2()
                    .rounded(px(design::radius::ROW))
                    .border_1()
                    .border_color(cx.theme().border.opacity(design::hairline::SHELL))
                    .hover(|style| style.bg(cx.theme().muted.opacity(0.55)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.dispatch(Command::ClipboardPaste(index), window, cx);
                        }),
                    )
                    .child(div().flex_1().min_w_0().text_sm().child(preview))
                    .child(
                        Button::new(("clipboard-remove", index))
                            .ghost()
                            .xsmall()
                            .icon(gpui_kit_assets::IconName::X)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.dispatch(Command::ClipboardRemove(index), window, cx);
                                }),
                            ),
                    ),
            );
        }
        Some(panel.child(list).into_any_element())
    }

    // ---- Read aloud ----

    pub(super) fn open_speech(&mut self, cx: &mut Context<Self>) {
        if self.speech.is_none() {
            self.speech = Some(SpeechState { rate_percent: 100 });
        }
        cx.notify();
    }

    pub(super) fn selected_text_for_clipboard(&self, cx: &App) -> String {
        if self.tab().preview_editing.is_some() {
            let value = self.block_editor.read(cx).value().to_string();
            let range = self.block_editor.read(cx).selected_range();
            value.get(range).unwrap_or_default().to_owned()
        } else {
            let editor = self.tab().editor.clone();
            let value = editor.read(cx).value().to_string();
            let range = editor.read(cx).selected_range();
            value.get(range).unwrap_or_default().to_owned()
        }
    }

    pub(super) fn speech_read(&mut self, selection_only: bool, cx: &mut Context<Self>) {
        let raw = if selection_only {
            let selected = self.selected_text_for_clipboard(cx);
            if selected.trim().is_empty() {
                self.report(t("没有选中文字。先选中一段，或点「朗读全文」。"), cx);
                return;
            }
            selected
        } else {
            self.tab().session.text()
        };
        let spoken = speech_text(&raw);
        if spoken.trim().is_empty() {
            self.report(t("没有可朗读的文字"), cx);
            return;
        }
        // Cap a single read; the guide says so.
        const SPEECH_MAX_CHARS: usize = 20_000;
        let truncated = spoken.chars().count() > SPEECH_MAX_CHARS;
        let spoken: String = spoken.chars().take(SPEECH_MAX_CHARS).collect();
        let chunks = speech_chunks(&spoken, 400);
        let rate = sapi_rate(
            self.speech
                .as_ref()
                .map(|state| state.rate_percent)
                .unwrap_or(100),
        );
        self.stop_speech();
        match spawn_speech(chunks.join("\n"), rate) {
            Ok(child) => {
                *self.shared.speech_child.borrow_mut() = Some(child);
                self.report(
                    if truncated {
                        t("正在朗读（文字太长，只读前 20000 字），点停止可随时停下")
                    } else {
                        t("正在朗读，点停止可随时停下")
                    },
                    cx,
                );
            }
            Err(error) => {
                self.report(
                    tf(
                        "朗读启动失败：{error}。朗读用 Windows 系统语音（SAPI），请确认系统语音可用。",
                        &[("error", error)],
                    ),
                    cx,
                );
            }
        }
        cx.notify();
    }

    pub(super) fn stop_speech(&mut self) {
        if let Some(mut child) = self.shared.speech_child.borrow_mut().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    pub(super) fn speech_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let state = self.speech.as_ref()?;
        let speaking = self
            .shared
            .speech_child
            .borrow_mut()
            .as_mut()
            .is_some_and(|child| child.try_wait().ok().flatten().is_none());
        Some(
            h_flex()
                .absolute()
                .left(px((self.viewport_w / 2. - 300.).max(12.)))
                .bottom(px(48.))
                .w(px(600.))
                .max_w(px((self.viewport_w - 24.).max(280.)))
                .items_center()
                .gap_2()
                .p_2()
                .rounded(px(design::radius::PANEL))
                .border_1()
                .border_color(cx.theme().border.opacity(design::hairline::SHELL))
                .bg(cx.theme().popover)
                .text_color(cx.theme().popover_foreground)
                .shadow_md()
                .occlude()
                .child(gpui_component::Icon::new(gpui_kit_assets::IconName::Speech).small())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                        this.dispatch(
                            Command::DialogDragBegin(
                                "speech",
                                event.position.x.as_f32(),
                                event.position.y.as_f32(),
                            ),
                            window,
                            cx,
                        );
                    }),
                )
                .child(div().text_sm().child(if speaking {
                    t("朗读中…")
                } else {
                    t("朗读")
                }))
                .child(
                    Button::new("speech-selection")
                        .small()
                        .label(t("朗读选中"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dispatch(Command::SpeechReadSelection, window, cx);
                        })),
                )
                .child(
                    Button::new("speech-all")
                        .ghost()
                        .small()
                        .label(t("朗读全文"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dispatch(Command::SpeechReadAll, window, cx);
                        })),
                )
                .child(
                    Button::new("speech-stop")
                        .ghost()
                        .small()
                        .label(t("停止"))
                        .disabled(!speaking)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dispatch(Command::SpeechStop, window, cx);
                        })),
                )
                .child(div().flex_1())
                .child(div().text_xs().child(t("语速")))
                .child(
                    Button::new("speech-slower")
                        .ghost()
                        .xsmall()
                        .label("−")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dispatch(Command::SpeechRate(-10), window, cx);
                        })),
                )
                .child(div().text_xs().child(format!("{}%", state.rate_percent)))
                .child(
                    Button::new("speech-faster")
                        .ghost()
                        .xsmall()
                        .label("+")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dispatch(Command::SpeechRate(10), window, cx);
                        })),
                )
                .child(
                    Button::new("speech-close")
                        .ghost()
                        .xsmall()
                        .icon(gpui_kit_assets::IconName::Close)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dispatch(Command::CloseSpeech, window, cx);
                        })),
                )
                .into_any_element(),
        )
    }

    // ---- QR share ----

    pub(super) fn insert_into_editor(
        &mut self,
        text: &str,
        cursor_inside: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tab().preview_editing.is_some() {
            let value = self.block_editor.read(cx).value().to_string();
            let range = self.block_editor.read(cx).selected_range();
            let (next, cursor) = splice(&value, range, text, cursor_inside);
            let block_editor = self.block_editor.clone();
            block_editor.update(cx, |editor, cx| {
                editor.set_value(next.clone(), window, cx);
                editor.set_selected_range(cursor..cursor, cx);
                editor.focus(window, cx);
            });
            self.apply_block_edit(&next, window, cx);
        } else {
            let editor = self.tab().editor.clone();
            let value = editor.read(cx).value().to_string();
            let range = editor.read(cx).selected_range();
            let (next, cursor) = splice(&value, range, text, cursor_inside);
            editor.update(cx, |editor, cx| {
                editor.set_value(next, window, cx);
                editor.set_selected_range(cursor..cursor, cx);
                editor.focus(window, cx);
            });
            if self.tab().mode == Mode::Preview {
                self.tab_mut().mode = Mode::Source;
            }
        }
        cx.notify();
    }
}

fn splice(
    value: &str,
    range: std::ops::Range<usize>,
    text: &str,
    cursor_inside: Option<usize>,
) -> (String, usize) {
    let start = range.start.min(value.len());
    let end = range.end.min(value.len()).max(start);
    let mut next = String::with_capacity(value.len() + text.len());
    next.push_str(&value[..start]);
    next.push_str(text);
    next.push_str(&value[end..]);
    let cursor = start + cursor_inside.unwrap_or(text.len()).min(text.len());
    (next, cursor)
}

const MIND_NODE_W: f32 = 190.;
const MIND_NODE_H: f32 = 42.;
const GRAPH_NODE_W: f32 = 150.;
const GRAPH_NODE_H: f32 = 36.;

fn node_at(
    view: &CanvasView,
    pos: &[(f32, f32)],
    at: (f32, f32),
    node_w: f32,
    node_h: f32,
) -> Option<usize> {
    // Topmost (last drawn) node wins.
    pos.iter().enumerate().rev().find_map(|(index, world)| {
        let (sx, sy) = view.screen(*world);
        ((at.0 - sx).abs() <= node_w * view.zoom / 2.
            && (at.1 - sy).abs() <= node_h * view.zoom / 2.)
            .then_some(index)
    })
}

fn canvas_drag_move(view: &mut CanvasView, pos: &mut [(f32, f32)], at: (f32, f32)) {
    let Some(drag) = &mut view.drag else {
        return;
    };
    let dx = at.0 - drag.start.0;
    let dy = at.1 - drag.start.1;
    if dx.abs() + dy.abs() > 4. {
        drag.moved = true;
    }
    match drag.node {
        Some(index) => {
            if let Some(slot) = pos.get_mut(index) {
                *slot = (
                    drag.orig_node.0 + dx / view.zoom,
                    drag.orig_node.1 + dy / view.zoom,
                );
            }
        }
        None => {
            view.pan = (drag.orig_pan.0 + dx, drag.orig_pan.1 + dy);
        }
    }
}

fn scroll_zoom_factor(event: &gpui::ScrollEvent) -> f32 {
    let steps = match event.delta {
        gpui::ScrollDelta::Lines(delta) => delta.y / 3.,
        gpui::ScrollDelta::Pixels(delta) => delta.y.as_f32() / 50.,
    };
    if steps == 0. {
        1.
    } else {
        (1.12f32).powf(steps.clamp(-3., 3.))
    }
}

/// Full-window canvas shell: opaque background + header slot. The
/// caller adds the interactive area, nodes, hint, then the header
/// last so it paints (and clicks) above the canvas.
fn canvas_overlay(cx: &mut Context<EditorView>) -> gpui::Div {
    div()
        .absolute()
        .inset_0()
        .occlude()
        .bg(cx.theme().background)
        .text_color(cx.theme().foreground)
}

fn canvas_header(
    title: &str,
    subtitle: &str,
    close: Command,
    reset: Command,
    cx: &mut Context<EditorView>,
) -> gpui::AnyElement {
    h_flex()
        .absolute()
        .top(px(12.))
        .left(px(16.))
        .right(px(16.))
        .items_center()
        .gap_2()
        .occlude()
        .child(
            div()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(title.to_owned()),
        )
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(subtitle.to_owned()),
        )
        .child(div().flex_1())
        .child(
            Button::new("canvas-reset")
                .ghost()
                .small()
                .label(t("重置视图"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.dispatch(reset.clone(), window, cx);
                })),
        )
        .child(
            Button::new("canvas-close")
                .ghost()
                .small()
                .icon(gpui_kit_assets::IconName::Close)
                .label(t("关闭"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.dispatch(close.clone(), window, cx);
                })),
        )
        .into_any_element()
}

fn canvas_hint(hint: &str, cx: &mut Context<EditorView>) -> gpui::AnyElement {
    div()
        .absolute()
        .left(px(16.))
        .bottom(px(14.))
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(hint.to_owned())
        .into_any_element()
}

fn canvas_note(note: &str, cx: &mut Context<EditorView>) -> gpui::AnyElement {
    div()
        .absolute()
        .left(px(16.))
        .bottom(px(34.))
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(note.to_owned())
        .into_any_element()
}

/// Edge lines under the nodes; mind-map edges bend at the midpoint
/// (elbow), graph edges are straight.
fn edge_canvas(
    edges: Vec<((f32, f32), (f32, f32))>,
    color: gpui::Hsla,
    elbow: bool,
) -> gpui::AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let origin = bounds.origin;
            for ((fx, fy), (tx, ty)) in &edges {
                let from = point(origin.x + px(*fx), origin.y + px(*fy));
                let to = point(origin.x + px(*tx), origin.y + px(*ty));
                let mut builder = PathBuilder::stroke(px(1.6));
                builder.move_to(from);
                if elbow {
                    let mid_x = origin.x + px((fx + tx) / 2.);
                    builder.line_to(point(mid_x, from.y));
                    builder.line_to(point(mid_x, to.y));
                }
                builder.line_to(to);
                if let Ok(path) = builder.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

fn spawn_speech(text: String, rate: i32) -> Result<std::process::Child, String> {
    #[cfg(windows)]
    {
        use std::io::Write as _;
        use std::os::windows::process::CommandExt as _;
        const SCRIPT: &str = "Add-Type -AssemblyName System.Speech; \
            $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; \
            $s.Rate = $env:EIRVAN_SPEECH_RATE; \
            $t = [Console]::In.ReadToEnd(); \
            if ($t.Trim().Length -gt 0) { $s.Speak($t) }";
        let mut command = std::process::Command::new("powershell");
        command
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                SCRIPT,
            ])
            .env("EIRVAN_SPEECH_RATE", rate.to_string())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            // CREATE_NO_WINDOW: no console flash while reading.
            .creation_flags(0x0800_0000);
        let mut child = command.spawn().map_err(|error| error.to_string())?;
        if let Some(mut stdin) = child.stdin.take() {
            std::thread::spawn(move || {
                let _ = stdin.write_all(text.as_bytes());
            });
        }
        Ok(child)
    }
    #[cfg(not(windows))]
    {
        let _ = (text, rate);
        Err(t("当前系统不是 Windows，没有系统语音可调用").to_owned())
    }
}

// Re-exported for the shared-state field type in editor_view.rs.
pub(super) type SharedClipboardHistory = std::rc::Rc<std::cell::RefCell<ClipboardHistory>>;
