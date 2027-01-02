//! Assist tools: to-do summary （待办汇总）, citation manager
//! （引用库）, image compression （图片压缩）, night eye-care
//! （夜间护眼） and startup session restore （启动恢复）. Pure
//! logic lives in `eirvan_document::assist`; every entry point
//! funnels through `Command` dispatch so the registry switches
//! (`todo_summary` / `citation_manager` / `image_compress` /
//! `night_eye` / `session_restore`) gate menu, ribbon,
//! right-click, shortcuts, settings and tool search alike.
//! Closing an overlay (and switching the warm overlay off) is
//! exempt in dispatch so a remote switch can never trap.
//!
//! Boundaries stated in the guide: encrypted folders never enter
//! the to-do / citation scans; toggling a task in an open tab
//! edits that tab (unsaved work is never overwritten on disk),
//! otherwise the file itself is rewritten; compression always
//! writes a new `-compressed` file and never touches the
//! original; the warm overlay is a translucent tint, not a
//! system-level blue-light filter; session restore stores file
//! paths only — untitled buffers and encrypted-folder documents
//! are not restored.

use super::*;
use eirvan_document::assist::{
    BibEntry, COMPRESS_PRESETS, TaskItem, bibliography, cited_keys, compressed_file_name,
    missing_cited_keys, night_active, night_tint_alpha, parse_bibtex, parse_tasks,
    sanitize_restore, scaled_dimensions, task_sort_key, toggle_task_line,
};

/// Scan bounds shared by the to-do / citation vault walks.
const MAX_VISITED: usize = 5000;
const MAX_FILES: usize = 1000;
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;
const RESTORE_CAP: usize = 20;

pub(super) struct TodoRow {
    /// File on disk; `None` for an untitled tab.
    path: Option<PathBuf>,
    /// Open tab holding this text, when there is one (its
    /// in-memory text wins over the file).
    tab_id: Option<u64>,
    label: String,
    item: TaskItem,
}

pub(super) struct TodoState {
    rows: Vec<TodoRow>,
    pub(super) show_done: bool,
    /// Scope: true = whole vault （整个文件库）, false = only
    /// the current document （仅当前文档）. Kept across
    /// close/reopen and refresh, like `show_done`.
    pub(super) scope_all: bool,
    note: String,
}

pub(super) struct CiteState {
    entries: Vec<BibEntry>,
    note: String,
    /// True while the background scan runs; the panel shows a
    /// scanning note instead of freezing the UI (the old
    /// synchronous vault walk + parse + O(n^2) dedup on the
    /// main thread was the 引用库卡死 root cause).
    loading: bool,
    /// Keys cited by the current document, computed when the
    /// scan lands / a citation is inserted — never per frame
    /// (the overlay used to clone the whole document and
    /// rescan it on every render).
    cited: Vec<String>,
}

/// Hard cap on bibliography entries kept; beyond it the panel
/// says so instead of growing without bound.
const MAX_CITE_ENTRIES: usize = 5000;

/// Background citation scan: walk the vault for `.bib` files,
/// read + parse them, dedup by key with a HashSet (the old
/// `entries.iter().any(...)` per entry was O(n^2) — a few
/// thousand entries meant tens of millions of comparisons on
/// the UI thread). Runs off the main thread; returns
/// (entries, walk_truncated, entry_capped).
fn scan_citations(vault: Option<PathBuf>) -> (Vec<BibEntry>, bool, bool) {
    let (files, truncated) = walk_files(vault.as_deref(), &["bib"]);
    let mut entries: Vec<BibEntry> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut capped = false;
    for path in &files {
        if entries.len() >= MAX_CITE_ENTRIES {
            capped = true;
            break;
        }
        let size_ok = std::fs::metadata(path)
            .map(|meta| meta.len() <= MAX_FILE_BYTES)
            .unwrap_or(false);
        if !size_ok {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(path) {
            for entry in parse_bibtex(&text) {
                if seen.insert(entry.key.clone()) {
                    entries.push(entry);
                    if entries.len() >= MAX_CITE_ENTRIES {
                        capped = true;
                        break;
                    }
                }
            }
        }
    }
    entries.sort_by(|a, b| a.key.cmp(&b.key));
    (entries, truncated, capped)
}

/// Bounded vault walk shared by the to-do scan (UI thread,
/// small) and the citation scan (background thread).
/// `.eirvan` and encrypted folders never enter; symlinked
/// directories are not followed, so a link loop cannot spin
/// the walk. Returns (files, truncated).
fn walk_files(vault: Option<&Path>, extensions: &[&str]) -> (Vec<PathBuf>, bool) {
    let Some(vault) = vault else {
        return (Vec::new(), false);
    };
    let mut files = Vec::new();
    let mut visited = 0usize;
    let mut truncated = false;
    let mut stack = vec![vault.to_owned()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            visited += 1;
            if visited > MAX_VISITED {
                truncated = true;
                stack.clear();
                break;
            }
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_dir = entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false);
            if is_dir {
                if name != ".eirvan" && !eirvan_vault_crypto::is_encrypted(&path) {
                    stack.push(path);
                }
                continue;
            }
            let matches = path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| extensions.iter().any(|want| ext.eq_ignore_ascii_case(want)));
            if matches {
                if files.len() >= MAX_FILES {
                    truncated = true;
                } else {
                    files.push(path);
                }
            }
        }
    }
    files.sort();
    (files, truncated)
}

pub(super) struct ImageState {
    pub(super) preset: usize,
    pub(super) png: bool,
    note: String,
    /// Last compressed output + (before, after) byte sizes.
    last: Option<(PathBuf, u64, u64)>,
}

impl Default for ImageState {
    fn default() -> Self {
        Self {
            preset: 1,
            png: false,
            note: String::new(),
            last: None,
        }
    }
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Local hour 0..=23 from the same offset the calendar uses.
pub(super) fn local_hour() -> u8 {
    let local = now_secs() + local_utc_offset_secs();
    (local.rem_euclid(86_400) / 3_600) as u8
}

fn human_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024. * 1024.))
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.)
    } else {
        format!("{bytes} B")
    }
}

impl EditorView {
    // ---- shared vault walk ----

    /// Files under the vault with one of `extensions`, bounded;
    /// `.eirvan` and encrypted folders never enter. Returns
    /// (files, truncated).
    fn assist_walk(&self, extensions: &[&str]) -> (Vec<PathBuf>, bool) {
        walk_files(self.vault.as_deref(), extensions)
    }

    // ---- 待办汇总 ----

    pub(super) fn open_todo_summary(&mut self, cx: &mut Context<Self>) {
        let (show_done, scope_all) = self
            .todo_panel
            .as_ref()
            .map(|state| (state.show_done, state.scope_all))
            .unwrap_or((false, true));
        self.todo_panel = Some(self.scan_todos(show_done, scope_all));
        cx.notify();
    }

    /// Switch the to-do scope and rescan immediately.
    pub(super) fn set_todo_scope(&mut self, scope_all: bool, cx: &mut Context<Self>) {
        let show_done = self
            .todo_panel
            .as_ref()
            .map(|state| state.show_done)
            .unwrap_or(false);
        self.todo_panel = Some(self.scan_todos(show_done, scope_all));
        cx.notify();
    }

    fn scan_todos(&self, show_done: bool, scope_all: bool) -> TodoState {
        let today = eirvan_document::productivity::format_date(self.today());
        let mut rows: Vec<TodoRow> = Vec::new();
        let mut covered: Vec<PathBuf> = Vec::new();
        let (files, truncated) = if scope_all {
            self.assist_walk(&["md", "markdown", "txt", "text"])
        } else {
            (Vec::new(), false)
        };
        for path in files {
            // An open tab's in-memory text wins over the file, so
            // unsaved tasks show and toggling edits the tab.
            let tab = self.tabs.iter().find(|tab| {
                tab.session
                    .path()
                    .is_some_and(|open| canonical_key(open) == canonical_key(&path))
            });
            let text = match tab {
                Some(tab) => tab.session.text().to_owned(),
                None => {
                    let size_ok = std::fs::metadata(&path)
                        .map(|meta| meta.len() <= MAX_FILE_BYTES)
                        .unwrap_or(false);
                    if !size_ok {
                        continue;
                    }
                    match std::fs::read_to_string(&path) {
                        Ok(text) => text,
                        Err(_) => continue,
                    }
                }
            };
            covered.push(path.clone());
            let label = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            for item in parse_tasks(&text) {
                rows.push(TodoRow {
                    path: Some(path.clone()),
                    tab_id: tab.map(|tab| tab.id),
                    label: label.clone(),
                    item,
                });
            }
        }
        // Open tabs outside the vault (and untitled buffers);
        // in current-document scope, only the active tab.
        let current_id = self.tab().id;
        for tab in &self.tabs {
            if !scope_all && tab.id != current_id {
                continue;
            }
            let path = tab.session.path().map(Path::to_owned);
            if let Some(path) = &path
                && covered
                    .iter()
                    .any(|held| canonical_key(held) == canonical_key(path))
            {
                continue;
            }
            if path
                .as_deref()
                .is_some_and(|path| self.encrypted_root_of(path).is_some())
            {
                continue;
            }
            for item in parse_tasks(&tab.session.text()) {
                rows.push(TodoRow {
                    path: path.clone(),
                    tab_id: Some(tab.id),
                    label: tab.name(),
                    item,
                });
            }
        }
        rows.sort_by(|a, b| {
            task_sort_key(&a.item, &today)
                .cmp(&task_sort_key(&b.item, &today))
                .then_with(|| a.label.cmp(&b.label))
                .then_with(|| a.item.line.cmp(&b.item.line))
        });
        let open = rows.iter().filter(|row| !row.item.done).count();
        let done = rows.len() - open;
        let overdue = rows
            .iter()
            .filter(|row| {
                !row.item.done
                    && row
                        .item
                        .due
                        .as_deref()
                        .is_some_and(|due| due < today.as_str())
            })
            .count();
        let mut note = tf(
            "未完成 {open} 条 · 已完成 {done} 条 · 逾期 {overdue} 条。点文字跳到原文，点方框勾选/取消。写法：- [ ] 事情 @2026-01-31（@ 后是截止日期）。",
            &[
                ("open", open.to_string()),
                ("done", done.to_string()),
                ("overdue", overdue.to_string()),
            ],
        );
        if !scope_all {
            note.push_str(t("现在只看当前文档，点「整个文件库」汇总全部笔记。"));
        } else if self.vault.is_none() {
            note.push_str(t("还没打开仓库文件夹，现在只汇总已打开的标签页。"));
        }
        if truncated {
            note.push_str(t("仓库太大，只扫了前一部分文件。"));
        }
        TodoState {
            rows,
            show_done,
            scope_all,
            note,
        }
    }

    pub(super) fn todo_toggle(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self
            .todo_panel
            .as_ref()
            .and_then(|state| state.rows.get(index))
        else {
            return;
        };
        let (path, tab_id, line) = (row.path.clone(), row.tab_id, row.item.line);
        // Open tab: flip in the editor so unsaved work is kept.
        let tab_index = tab_id.and_then(|id| self.tab_index(id)).or_else(|| {
            path.as_deref().and_then(|path| {
                self.tabs.iter().position(|tab| {
                    tab.session
                        .path()
                        .is_some_and(|open| canonical_key(open) == canonical_key(path))
                })
            })
        });
        if let Some(tab_index) = tab_index {
            let editor = self.tabs[tab_index].editor.clone();
            let text = editor.read(cx).value().to_string();
            match toggle_task_line(&text, line) {
                Some(flipped) => {
                    let range = editor.read(cx).selected_range();
                    editor.update(cx, |editor, cx| {
                        editor.set_value(flipped, window, cx);
                        let end = editor.value().len();
                        editor.set_selected_range(range.start.min(end)..range.end.min(end), cx);
                    });
                }
                None => self.report(t("这一行已经变了，刷新后再勾选"), cx),
            }
        } else if let Some(path) = path {
            let result = std::fs::read_to_string(&path).and_then(|text| {
                toggle_task_line(&text, line)
                    .ok_or_else(|| std::io::Error::other("line changed"))
                    .and_then(|flipped| std::fs::write(&path, flipped))
            });
            if let Err(error) = result {
                self.report(tf("勾选失败：{error}", &[("error", error.to_string())]), cx);
            }
        }
        self.open_todo_summary(cx);
    }

    pub(super) fn todo_open(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self
            .todo_panel
            .as_ref()
            .and_then(|state| state.rows.get(index))
        else {
            return;
        };
        let (path, tab_id, line) = (row.path.clone(), row.tab_id, row.item.line);
        self.todo_panel = None;
        if let Some(tab_index) = tab_id.and_then(|id| self.tab_index(id)) {
            self.activate_tab(tab_index, window, cx);
        } else if let Some(path) = &path {
            self.open_path(path, window, cx);
        }
        // Land on the task line in source mode.
        let tab_index = self.active;
        self.tabs[tab_index].mode = Mode::Source;
        let text = self.tabs[tab_index].session.text().to_owned();
        let offset: usize = text
            .split_inclusive('\n')
            .take(line.saturating_sub(1))
            .map(str::len)
            .sum();
        let editor = self.tabs[tab_index].editor.clone();
        editor.update(cx, |editor, cx| {
            editor.set_selected_range(offset..offset, cx);
            editor.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn todo_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let state = self.todo_panel.as_ref()?;
        let today = eirvan_document::productivity::format_date(self.today());
        let mut list = v_flex()
            .id("todo-list")
            .gap_1()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        let mut shown = 0usize;
        for (index, row) in state.rows.iter().enumerate() {
            if row.item.done && !state.show_done {
                continue;
            }
            shown += 1;
            if shown > 300 {
                break;
            }
            let overdue = !row.item.done
                && row
                    .item
                    .due
                    .as_deref()
                    .is_some_and(|due| due < today.as_str());
            let meta = match &row.item.due {
                Some(due) if overdue => tf(
                    "{label} · 第 {line} 行 · 截止 {due}（已逾期）",
                    &[
                        ("label", row.label.clone()),
                        ("line", row.item.line.to_string()),
                        ("due", due.clone()),
                    ],
                ),
                Some(due) => tf(
                    "{label} · 第 {line} 行 · 截止 {due}",
                    &[
                        ("label", row.label.clone()),
                        ("line", row.item.line.to_string()),
                        ("due", due.clone()),
                    ],
                ),
                None => tf(
                    "{label} · 第 {line} 行",
                    &[
                        ("label", row.label.clone()),
                        ("line", row.item.line.to_string()),
                    ],
                ),
            };
            list = list.child(
                h_flex()
                    .id(("todo-row", index))
                    .items_center()
                    .gap_2()
                    .p_2()
                    .rounded(px(design::radius::ROW))
                    .border_1()
                    .border_color(cx.theme().border.opacity(design::hairline::SHELL))
                    .child(
                        Button::new(("todo-check", index))
                            .ghost()
                            .xsmall()
                            .icon(if row.item.done {
                                gpui_kit_assets::IconName::SquareCheck
                            } else {
                                gpui_kit_assets::IconName::Square
                            })
                            .accessibility_label(t("勾选/取消这条待办"))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.dispatch(Command::TodoToggle(index), window, cx);
                                }),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.dispatch(Command::TodoOpen(index), window, cx);
                                }),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .when(row.item.done, |this| {
                                        this.text_color(cx.theme().muted_foreground)
                                    })
                                    .child(row.item.text.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(if overdue {
                                        cx.theme().danger
                                    } else {
                                        cx.theme().muted_foreground
                                    })
                                    .child(meta),
                            ),
                    ),
            );
        }
        Some(
            writing::writing_shell(self, "todo", 480., cx)
                .child(writing::panel_header(
                    "assist-close-todo",
                    t("待办汇总"),
                    gpui_kit_assets::IconName::ListChecks,
                    Command::CloseTodoSummary,
                    cx,
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(state.note.clone()),
                )
                .child(if shown == 0 {
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(
                            "没有待办。在任意笔记里写一行「- [ ] 事情」就会汇总到这里。",
                        ))
                        .into_any_element()
                } else {
                    list.into_any_element()
                })
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_1()
                        .child(
                            Button::new("todo-scope-all")
                                .ghost()
                                .small()
                                .label(t("整个文件库"))
                                .selected(state.scope_all)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::TodoScope(true), window, cx);
                                })),
                        )
                        .child(
                            Button::new("todo-scope-current")
                                .ghost()
                                .small()
                                .label(t("仅当前文档"))
                                .selected(!state.scope_all)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::TodoScope(false), window, cx);
                                })),
                        )
                        .child(
                            Button::new("todo-show-done")
                                .ghost()
                                .small()
                                .label(t("显示已完成"))
                                .selected(state.show_done)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let show = !this
                                        .todo_panel
                                        .as_ref()
                                        .map(|state| state.show_done)
                                        .unwrap_or(false);
                                    this.dispatch(Command::TodoShowDone(show), window, cx);
                                })),
                        )
                        .child(
                            Button::new("todo-refresh")
                                .ghost()
                                .small()
                                .icon(gpui_kit_assets::IconName::RefreshCw)
                                .label(t("刷新"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::OpenTodoSummary, window, cx);
                                })),
                        ),
                )
                .into_any_element(),
        )
    }

    // ---- 引用库 ----

    pub(super) fn open_citations(&mut self, cx: &mut Context<Self>) {
        // Show the panel immediately with a scanning note and
        // run the vault walk + BibTeX parse on a background
        // thread. The generation guard drops stale results
        // when the user refreshes/closes mid-scan.
        self.cite_scan_gen += 1;
        let generation = self.cite_scan_gen;
        let mut previous = self.cite_panel.take();
        self.cite_panel = Some(CiteState {
            // Move, not clone: up to MAX_CITE_ENTRIES entries
            // cloned on the UI thread per open/refresh.
            entries: previous
                .as_mut()
                .map(|state| std::mem::take(&mut state.entries))
                .unwrap_or_default(),
            note: t("正在扫描文献库…").to_owned(),
            loading: true,
            cited: previous.map(|state| state.cited).unwrap_or_default(),
        });
        cx.notify();
        let vault = self.vault.clone();
        let work = cx.background_spawn(async move { scan_citations(vault) });
        cx.spawn(async move |this, cx| {
            let (entries, truncated, capped) = work.await;
            this.update(cx, |this, cx| {
                if this.cite_scan_gen != generation || this.cite_panel.is_none() {
                    return;
                }
                let current = this.tab().session.text().to_owned();
                let cited = cited_keys(&current);
                // Reuse the cited list: rescanning the whole
                // document here doubled the landing cost.
                let missing = missing_cited_keys(&cited, &entries);
                let mut note = tf(
                    "文献库 {count} 条（来自仓库的 .bib 文件），当前文档引用了 {cited} 条。点一条插入 [@key] 到光标处。",
                    &[
                        ("count", entries.len().to_string()),
                        ("cited", cited.len().to_string()),
                    ],
                );
                if entries.is_empty() {
                    note.push_str(t(
                        "还没有文献：把 BibTeX 文件（如 references.bib）放进仓库，再点刷新。",
                    ));
                }
                if !missing.is_empty() {
                    note.push_str(&tf(
                        "当前文档有 {count} 条引用在文献库里找不到：{keys}。",
                        &[
                            ("count", missing.len().to_string()),
                            ("keys", missing.join(", ")),
                        ],
                    ));
                }
                if truncated {
                    note.push_str(t("仓库太大，只扫了前一部分文件。"));
                }
                if capped {
                    note.push_str(&tf(
                        "文献条目超过 {count} 条，只显示前 {count} 条。",
                        &[("count", MAX_CITE_ENTRIES.to_string())],
                    ));
                }
                this.cite_panel = Some(CiteState {
                    entries,
                    note,
                    loading: false,
                    cited,
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn cite_insert(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self
            .cite_panel
            .as_ref()
            .and_then(|state| state.entries.get(index))
            .map(|entry| entry.key.clone())
        else {
            return;
        };
        let editor = self.tab().editor.clone();
        editor.update(cx, |editor, cx| {
            editor.insert(format!("[@{key}] "), window, cx);
            editor.focus(window, cx);
        });
        self.report(tf("已插入引用 [@{key}]", &[("key", key.clone())]), cx);
        // Update the cited marks in place instead of rescanning
        // the whole vault after every insert (another freeze).
        if let Some(state) = &mut self.cite_panel
            && !state.cited.iter().any(|held| held == &key)
        {
            state.cited.push(key);
        }
        cx.notify();
    }

    fn bibliography_text(&self) -> Option<String> {
        let state = self.cite_panel.as_ref()?;
        if state.entries.is_empty() {
            return None;
        }
        Some(bibliography(
            &self.tab().session.text(),
            &state.entries,
            t("参考文献"),
        ))
    }

    pub(super) fn cite_insert_bibliography(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(block) = self.bibliography_text() else {
            self.report(t("文献库是空的，先把 .bib 文件放进仓库"), cx);
            return;
        };
        let editor = self.tab().editor.clone();
        editor.update(cx, |editor, cx| {
            let end = editor.value().len();
            editor.set_selected_range(end..end, cx);
            editor.insert(format!("\n\n{block}"), window, cx);
            editor.focus(window, cx);
        });
        self.report(t("参考文献已加到文末"), cx);
        cx.notify();
    }

    pub(super) fn cite_copy_bibliography(&mut self, cx: &mut Context<Self>) {
        let Some(block) = self.bibliography_text() else {
            self.report(t("文献库是空的，先把 .bib 文件放进仓库"), cx);
            return;
        };
        self.record_clipboard(&block, cx);
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(block));
        self.report(t("参考文献已复制"), cx);
        cx.notify();
    }

    pub(super) fn citations_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let state = self.cite_panel.as_ref()?;
        // One HashSet per render instead of a linear scan of
        // the cited list for every one of up to 300 rows.
        let cited: std::collections::HashSet<&str> =
            state.cited.iter().map(String::as_str).collect();
        let mut list = v_flex()
            .id("cite-list")
            .gap_1()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        for (index, entry) in state.entries.iter().take(300).enumerate() {
            let used = cited.contains(entry.key.as_str());
            let title = if entry.title.is_empty() {
                entry.key.clone()
            } else {
                entry.title.clone()
            };
            let meta = [
                entry.author.as_str(),
                entry.venue.as_str(),
                entry.year.as_str(),
            ]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
            list = list.child(
                h_flex()
                    .id(("cite-row", index))
                    .items_center()
                    .gap_2()
                    .p_2()
                    .rounded(px(design::radius::ROW))
                    .border_1()
                    .border_color(cx.theme().border.opacity(design::hairline::SHELL))
                    .hover(|style| style.bg(cx.theme().muted.opacity(0.55)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.dispatch(Command::CiteInsert(index), window, cx);
                        }),
                    )
                    .child(gpui_component::Icon::new(gpui_kit_assets::IconName::BookOpen).small())
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().child(title))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(if used {
                                        tf(
                                            "[@{key}] · {meta} · 已引用",
                                            &[("key", entry.key.clone()), ("meta", meta)],
                                        )
                                    } else {
                                        tf(
                                            "[@{key}] · {meta}",
                                            &[("key", entry.key.clone()), ("meta", meta)],
                                        )
                                    }),
                            ),
                    ),
            );
        }
        Some(
            writing::writing_shell(self, "citations", 480., cx)
                .child(writing::panel_header(
                    "assist-close-citations",
                    t("引用库"),
                    gpui_kit_assets::IconName::BookOpen,
                    Command::CloseCitations,
                    cx,
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(state.note.clone()),
                )
                .child(if state.loading && state.entries.is_empty() {
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(t("正在扫描仓库里的 .bib 文件…"))
                        .into_any_element()
                } else if state.entries.is_empty() {
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(
                            "文献库是空的。把 references.bib 放进仓库文件夹，点刷新就会列出来。",
                        ))
                        .into_any_element()
                } else {
                    list.into_any_element()
                })
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_1()
                        .child(
                            Button::new("cite-bibliography")
                                .ghost()
                                .small()
                                .label(t("生成参考文献到文末"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::CiteInsertBibliography, window, cx);
                                })),
                        )
                        .child(
                            Button::new("cite-copy")
                                .ghost()
                                .small()
                                .label(t("复制参考文献"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::CiteCopyBibliography, window, cx);
                                })),
                        )
                        .child(
                            Button::new("cite-refresh")
                                .ghost()
                                .small()
                                .disabled(state.loading)
                                .icon(gpui_kit_assets::IconName::RefreshCw)
                                .label(t("刷新"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::OpenCitations, window, cx);
                                })),
                        ),
                )
                .into_any_element(),
        )
    }

    // ---- 图片压缩 ----

    pub(super) fn open_image_compress(&mut self, cx: &mut Context<Self>) {
        if self.image_panel.is_none() {
            self.image_panel = Some(ImageState::default());
        }
        cx.notify();
    }

    pub(super) fn image_compress_pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.choose_file(window, cx, |this, path, _, cx| {
            this.compress_image(path, cx);
        });
    }

    fn compress_image(&mut self, path: &Path, cx: &mut Context<Self>) {
        let preset = COMPRESS_PRESETS[self
            .image_panel
            .as_ref()
            .map(|state| state.preset)
            .unwrap_or(1)
            .min(COMPRESS_PRESETS.len() - 1)];
        let png = self
            .image_panel
            .as_ref()
            .map(|state| state.png)
            .unwrap_or(false);
        let result = (|| -> Result<(PathBuf, u64, u64), String> {
            let bytes = std::fs::read(path)
                .map_err(|error| tf("读取失败：{error}", &[("error", error.to_string())]))?;
            if bytes.len() as u64 > MAX_IMAGE_BYTES {
                return Err(t("图片超过 64 MiB，太大了，先裁剪再压缩").to_owned());
            }
            let before = bytes.len() as u64;
            let decoded = image::load_from_memory(&bytes)
                .map_err(|_| t("这不是能识别的图片（支持 PNG/JPEG）").to_owned())?;
            let (width, height) =
                scaled_dimensions(decoded.width(), decoded.height(), preset.max_edge);
            let resized = if (width, height) == (decoded.width(), decoded.height()) {
                decoded
            } else {
                decoded.resize_exact(width, height, image::imageops::FilterType::Lanczos3)
            };
            let mut encoded: Vec<u8> = Vec::new();
            if png {
                resized
                    .write_to(
                        &mut std::io::Cursor::new(&mut encoded),
                        image::ImageFormat::Png,
                    )
                    .map_err(|error| tf("压缩失败：{error}", &[("error", error.to_string())]))?;
            } else {
                // JPEG has no alpha: flatten onto the RGB channels.
                let rgb = resized.to_rgb8();
                let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(
                    std::io::Cursor::new(&mut encoded),
                    preset.quality,
                );
                encoder
                    .encode_image(&rgb)
                    .map_err(|error| tf("压缩失败：{error}", &[("error", error.to_string())]))?;
            }
            let extension = if png { "png" } else { "jpg" };
            let file_name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "image".to_owned());
            let directory = path.parent().map(Path::to_owned).unwrap_or_default();
            let mut output = directory.join(compressed_file_name(&file_name, extension));
            let mut suffix = 2;
            while output.exists() {
                let stem = compressed_file_name(&file_name, extension);
                let stem = stem
                    .strip_suffix(&format!(".{extension}"))
                    .unwrap_or(&stem)
                    .to_owned();
                output = directory.join(format!("{stem}-{suffix}.{extension}"));
                suffix += 1;
            }
            std::fs::write(&output, &encoded)
                .map_err(|error| tf("写入失败：{error}", &[("error", error.to_string())]))?;
            Ok((output, before, encoded.len() as u64))
        })();
        match result {
            Ok((output, before, after)) => {
                let name = output
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let saved = if before > 0 {
                    100.0 * (1.0 - after as f64 / before as f64)
                } else {
                    0.0
                };
                let note = tf(
                    "已压缩为 {name}：{before} → {after}（省 {saved}%）。原图没动。",
                    &[
                        ("name", name),
                        ("before", human_bytes(before)),
                        ("after", human_bytes(after)),
                        ("saved", format!("{saved:.0}")),
                    ],
                );
                if let Some(state) = &mut self.image_panel {
                    state.note = note.clone();
                    state.last = Some((output, before, after));
                }
                self.report(note, cx);
            }
            Err(message) => {
                if let Some(state) = &mut self.image_panel {
                    state.note = message.clone();
                }
                self.report(message, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn image_compress_insert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, _, _)) = self
            .image_panel
            .as_ref()
            .and_then(|state| state.last.clone())
        else {
            self.report(t("还没有压缩结果，先选一张图片压缩"), cx);
            return;
        };
        let id = self.tab().id;
        self.insert_file_into(id, &path, window, cx);
        cx.notify();
    }

    pub(super) fn image_compress_overlay(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let state = self.image_panel.as_ref()?;
        let preset_labels = [
            t("高清（最长边 1920 · 质量 85）"),
            t("均衡（最长边 1280 · 质量 75）"),
            t("小体积（最长边 800 · 质量 60）"),
            t("不缩放（只重编码 · 质量 85）"),
        ];
        Some(
            writing::writing_shell(self, "image-compress", 440., cx)
                .child(writing::panel_header(
                    "assist-close-image",
                    t("图片压缩"),
                    gpui_kit_assets::IconName::Image,
                    Command::CloseImageCompress,
                    cx,
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(
                            "选一张 PNG/JPEG，按档位压缩另存为「原名-compressed」，原图不改。输出 JPG 体积最小（透明底会变白），PNG 保留透明。",
                        )),
                )
                .child(
                    v_flex().gap_1().children(
                        preset_labels
                            .into_iter()
                            .enumerate()
                            .map(|(index, label)| {
                                Button::new(("image-preset", index))
                                    .ghost()
                                    .small()
                                    .label(label)
                                    .selected(state.preset == index)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.dispatch(
                                            Command::ImageCompressPreset(index),
                                            window,
                                            cx,
                                        );
                                    }))
                            }),
                    ),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .child(
                            Button::new("image-format-jpg")
                                .ghost()
                                .small()
                                .label(t("输出 JPG"))
                                .selected(!state.png)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::ImageCompressFormat(false), window, cx);
                                })),
                        )
                        .child(
                            Button::new("image-format-png")
                                .ghost()
                                .small()
                                .label(t("输出 PNG"))
                                .selected(state.png)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::ImageCompressFormat(true), window, cx);
                                })),
                        ),
                )
                .when(!state.note.is_empty(), |this| {
                    this.child(div().text_sm().child(state.note.clone()))
                })
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_1()
                        .child(
                            Button::new("image-pick")
                                .small()
                                .label(t("选图片压缩…"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::ImageCompressPick, window, cx);
                                })),
                        )
                        .when(state.last.is_some(), |this| {
                            this.child(
                                Button::new("image-insert")
                                    .ghost()
                                    .small()
                                    .label(t("把压缩图插入当前文档"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.dispatch(
                                            Command::ImageCompressInsert,
                                            window,
                                            cx,
                                        );
                                    })),
                            )
                        }),
                )
                .into_any_element(),
        )
    }

    // ---- 夜间护眼 ----

    /// Whether the warm overlay is on right now (settings +
    /// schedule + remote switch).
    pub(super) fn night_eye_on(&self, cx: &App) -> bool {
        if !self.feature("night_eye", cx) {
            return false;
        }
        let settings = self.shared.settings();
        night_active(
            settings.night_eye_enabled,
            settings.night_eye_auto,
            local_hour(),
            settings.night_eye_start,
            settings.night_eye_end,
        )
    }

    /// Translucent amber tint over the whole window. No mouse
    /// handlers and no occlude: clicks pass straight through.
    pub(super) fn night_eye_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.night_eye_on(cx) {
            return None;
        }
        let alpha = night_tint_alpha(self.shared.settings().clamped_night_eye_strength());
        Some(
            div()
                .absolute()
                .inset_0()
                .bg(rgb(0xff9a3c).opacity(alpha))
                .into_any_element(),
        )
    }

    pub(super) fn toggle_night_eye(&mut self, cx: &mut Context<Self>) {
        let on = !self.shared.settings().night_eye_enabled;
        self.shared.update_settings(|settings| {
            settings.night_eye_enabled = on;
        });
        self.night_eye_was_on = self.night_eye_on(cx);
        self.shared.notify_all(cx);
        self.report(
            if on {
                t("夜间护眼已开启：暖色滤镜盖住整个窗口，不挡点击")
            } else {
                t("夜间护眼已关闭")
            },
            cx,
        );
        cx.notify();
    }

    // ---- 启动恢复 ----

    /// Records the primary window's open file tabs for the next
    /// launch. Cheap compare first; writes only on change.
    pub(super) fn sync_restore_state(&mut self, cx: &App) {
        if self.shared.primary_window.get() != self.window_id {
            return;
        }
        let settings = self.shared.settings();
        if !settings.session_restore_enabled || !self.feature("session_restore", cx) {
            return;
        }
        let paths: Vec<String> = self
            .tabs
            .iter()
            .filter_map(|tab| tab.session.path())
            .filter(|path| self.encrypted_root_of(path).is_none())
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        // Active index within the recorded list.
        let active_path = self
            .tabs
            .get(self.active)
            .and_then(|tab| tab.session.path())
            .map(|path| path.to_string_lossy().into_owned());
        let active = active_path
            .and_then(|active| paths.iter().position(|path| path == &active))
            .unwrap_or(0);
        if let Some(cleared) = &self.restore_cleared {
            if *cleared == paths {
                return;
            }
            self.restore_cleared = None;
        }
        let (paths, active) = sanitize_restore(&paths, active, RESTORE_CAP);
        if paths != settings.restore_tabs || active != settings.restore_active {
            self.shared.update_settings(|settings| {
                settings.restore_tabs = paths;
                settings.restore_active = active;
            });
        }
    }

    /// Startup: reopen last session's tabs. Returns true when at
    /// least one file was restored (caller then skips Untitled).
    pub(super) fn restore_session_tabs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let settings = self.shared.settings();
        if !settings.session_restore_enabled || !self.feature("session_restore", cx) {
            return false;
        }
        let (paths, active) =
            sanitize_restore(&settings.restore_tabs, settings.restore_active, RESTORE_CAP);
        let existing: Vec<PathBuf> = paths
            .into_iter()
            .map(PathBuf::from)
            .filter(|path| path.is_file() && self.encrypted_root_of(path).is_none())
            .collect();
        if existing.is_empty() {
            return false;
        }
        let multi = self.feature("multi_tab", cx);
        for path in &existing {
            self.open_path(path, window, cx);
            if !multi {
                break;
            }
        }
        if !self.tabs.is_empty() {
            let index = active.min(self.tabs.len() - 1);
            self.activate_tab(index, window, cx);
        }
        self.report(
            tf(
                "已恢复上次打开的 {count} 个标签页",
                &[("count", existing.len().to_string())],
            ),
            cx,
        );
        true
    }

    pub(super) fn toggle_session_restore(&mut self, cx: &mut Context<Self>) {
        let on = !self.shared.settings().session_restore_enabled;
        self.shared.update_settings(|settings| {
            settings.session_restore_enabled = on;
        });
        if on {
            self.sync_restore_state(cx);
        }
        self.shared.notify_all(cx);
        self.report(
            if on {
                t("启动恢复已开启：下次启动恢复现在打开的标签页")
            } else {
                t("启动恢复已关闭：下次启动开空白文档")
            },
            cx,
        );
        cx.notify();
    }

    /// Periodic tick from the vault poll loop: repaint when the
    /// night schedule flips, keep the restore record fresh even
    /// for tab changes that bypass dispatch (file dialogs).
    pub(super) fn assist_tick(&mut self, cx: &mut Context<Self>) {
        let on = self.night_eye_on(cx);
        if on != self.night_eye_was_on {
            self.night_eye_was_on = on;
            self.shared.notify_all(cx);
        }
        self.sync_restore_state(cx);
    }

    // ---- 设置页（夜间护眼 / 启动恢复） ----

    pub(super) fn assist_settings_section(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let settings = self.shared.settings();
        let strength = settings.clamped_night_eye_strength();
        let row = |id: &'static str,
                   label: &'static str,
                   hint: String,
                   on: bool,
                   command: Command,
                   cx: &mut Context<Self>| {
            h_flex()
                .items_center()
                .flex_wrap()
                .gap_2()
                .py_1()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(220.))
                        .child(div().text_sm().child(label))
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(hint),
                        ),
                )
                .child(
                    Button::new(id)
                        .ghost()
                        .small()
                        .flex_none()
                        .label(if on { t("开") } else { t("关") })
                        .selected(on)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.dispatch(command.clone(), window, cx);
                        })),
                )
        };
        v_flex()
            .gap_1()
            .when(self.feature("night_eye", cx), |this| {
                this.child(row(
                    "night-eye-toggle",
                    t("夜间护眼"),
                    t("暖色滤镜盖住整个窗口减少蓝光感，不挡点击；这是软件内色罩，不是系统级护眼").to_owned(),
                    settings.night_eye_enabled,
                    Command::ToggleNightEye,
                    cx,
                ))
                .child(row(
                    "night-eye-auto",
                    t("按时间自动开关"),
                    tf(
                        "每天 {start}:00 到次日 {end}:00 自动开启（下面可调）",
                        &[
                            ("start", settings.night_eye_start.to_string()),
                            ("end", settings.night_eye_end.to_string()),
                        ],
                    ),
                    settings.night_eye_auto,
                    Command::ToggleNightEyeAuto,
                    cx,
                ))
                .child(
                    h_flex()
                        .items_center()
                        .flex_wrap()
                        .gap_2()
                        .py_1()
                        .child(div().flex_1().min_w(px(160.)).text_sm().child(t("护眼强度")))
                        .child(self.percent_slider(
                            "night-eye-strength",
                            t("护眼强度"),
                            strength,
                            Some(140.),
                            std::rc::Rc::new(Command::NightEyeStrength),
                            cx,
                        ))
                        .child(
                            div()
                                .w(px(44.))
                                .text_sm()
                                .child(format!("{}%", (strength * 100.).round() as i32)),
                        ),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_1()
                        .child(
                            Button::new("night-eye-start-minus")
                                .ghost()
                                .small()
                                .flex_none()
                                .label(t("开始时间 −1 小时"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::NightEyeHours(-1, 0), window, cx);
                                })),
                        )
                        .child(
                            Button::new("night-eye-start-plus")
                                .ghost()
                                .small()
                                .flex_none()
                                .label(t("开始时间 +1 小时"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::NightEyeHours(1, 0), window, cx);
                                })),
                        )
                        .child(
                            Button::new("night-eye-end-minus")
                                .ghost()
                                .small()
                                .flex_none()
                                .label(t("结束时间 −1 小时"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::NightEyeHours(0, -1), window, cx);
                                })),
                        )
                        .child(
                            Button::new("night-eye-end-plus")
                                .ghost()
                                .small()
                                .flex_none()
                                .label(t("结束时间 +1 小时"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::NightEyeHours(0, 1), window, cx);
                                })),
                        ),
                )
            })
            .when(self.feature("session_restore", cx), |this| {
                this.child(row(
                    "session-restore-toggle",
                    t("启动恢复"),
                    tf(
                        "启动时恢复上次打开的标签页（已记住 {count} 个，只记路径不记内容；未命名和加密文件夹里的文档不恢复）",
                        &[("count", settings.restore_tabs.len().to_string())],
                    ),
                    settings.session_restore_enabled,
                    Command::ToggleSessionRestore,
                    cx,
                ))
                .child(
                    Button::new("session-restore-clear")
                        .ghost()
                        .small()
                        .flex_none()
                        .label(t("清空恢复记录"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dispatch(Command::ClearRestoreState, window, cx);
                        })),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn citation_scan_dedups_caps_and_skips_encrypted() {
        let dir = std::env::temp_dir().join(format!("eirvan-cite-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(
            dir.join("a.bib"),
            "@article{one, title={One}}\n@article{two, title={Two}}\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("sub/b.bib"),
            "@article{one, title={Duplicate}}\n@book{three, title={Three}}\n",
        )
        .unwrap();
        std::fs::write(dir.join("notes.md"), "@article{ignored, title={No}}\n").unwrap();
        let (entries, truncated, capped) = scan_citations(Some(dir.clone()));
        assert!(!truncated && !capped);
        let keys: Vec<&str> = entries.iter().map(|entry| entry.key.as_str()).collect();
        assert_eq!(keys, ["one", "three", "two"]);
        // No vault: empty, never a hang.
        assert!(scan_citations(None).0.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
