//! Unified frosted-glass context menus for the whole app.
//!
//! Why self-drawn: gpui-component 1.2.0's `Editor`/`Input`/
//! `Textarea` context-menu builder returns a `NativeMenu`, which
//! Windows renders as a Win32 `HMENU` — items can be replaced, but
//! the surface can never be glass, and its labels come from the
//! component locale (the English "Go to Definition / Cut / Copy"
//! menu). `PopupMenu` (menu-bar dropdowns) is GPUI-drawn and takes
//! the theme's glass `popover` token, but offers no custom surface
//! rendering either. So every right-click in EIRVAN goes through
//! this one component instead: pre-blurred frosted texture (the
//! fan_glass box-blur cache) under a translucent gradient,
//! highlight band, bright hairline and soft shadow. GPUI has no
//! live backdrop blur, so this is still an approximation — the
//! texture does not smear what actually moves behind the menu.
//!
//! Items are always left-aligned (icon + label at the left,
//! shortcut hint at the right), never centred. Every item carries
//! a `Command`, so execution still funnels through
//! `EditorView::dispatch` and its remote feature-switch check.
//!
//! Selecting an item always closes the menu first (see
//! `run_glass_menu_command`); the menu never relies on the
//! command's handler remembering to dismiss it. The only rows
//! that keep the menu open are submenu parents (they expand) and
//! the colour-dot rows (picking a colour can be repeated, and the
//! custom-colour dot swaps the menu for the colour picker).

use super::*;

/// Which text surface a text menu acts on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TextTarget {
    Editor,
    BlockEditor,
    ToolSearch,
    FileSearch,
    Name,
    Annotation,
    Password(u8),
    /// A named dialog field (clip URL, music link, theme-store
    /// search, find/replace…): native menu is disabled on every
    /// input, so without this right-click fell through to the
    /// shell menu behind the dialog.
    Field(&'static str),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TextOpKind {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    Find,
}

/// What a glass menu was opened on. One kind per right-clickable
/// surface in the app; anything not listed falls back to `Shell`
/// via the root element's right-click handler.
#[derive(Clone, PartialEq)]
pub enum GlassMenuKind {
    File(ContextTarget),
    PreviewBlock(usize),
    PreviewBlank,
    Editor,
    Input(TextTarget),
    Tab(usize),
    FolderTab,
    Settings,
    Guide,
    /// Ribbon / menu bar: ribbon display options, not document ops.
    Ribbon,
    /// Status bar: mode, word goal, calendar, account, updates.
    StatusBar,
    /// Ambient music page: playback + playlist actions.
    Music,
    /// A side-workspace icon: open/minimize/close that panel.
    Workspace(PanelKind),
    /// Inside a workspace panel (blank area / rows without
    /// their own menu): minimize/close that panel, never the
    /// generic shell menu.
    Panel(PanelKind),
    Shell,
    /// 「更多标题」dropdown from the ribbon （四/五/六级标题）.
    MoreHeadings,
    /// Settings choice dropdown: 0 动画效果 1 真毛玻璃
    /// 2 自动保存间隔 3 窗口按钮组风格. Width fits the text.
    SettingsChoice(u8),
    /// Image ratio presets for one preview image block.
    ImageRatio(usize),
    /// Ribbon 提示卡 dropdown: the user's callout cards.
    Callouts,
}

pub struct GlassMenuState {
    pub x: f32,
    pub y: f32,
    pub kind: GlassMenuKind,
    /// Top-level entry index under the mouse / keyboard cursor.
    pub hover: Option<usize>,
    /// Top-level submenu currently open, if any.
    pub open_submenu: Option<usize>,
    /// Keyboard cursor inside the open submenu.
    pub sub_hover: Option<usize>,
    /// Focus before the menu took it for arrow keys; restored
    /// when the menu is dismissed, before any command runs (the
    /// command may then move focus itself, e.g. rename).
    pub prev_focus: Option<FocusHandle>,
    /// Scroll state of the top-level panel, so a menu taller than
    /// the window can be wheeled / arrow-keyed through instead of
    /// running off the bottom edge.
    pub scroll: gpui::ScrollHandle,
    /// Scroll state of the submenu panel.
    pub sub_scroll: gpui::ScrollHandle,
}

impl GlassMenuState {
    pub fn new(x: f32, y: f32, kind: GlassMenuKind) -> Self {
        Self {
            x,
            y,
            kind,
            hover: None,
            open_submenu: None,
            sub_hover: None,
            prev_focus: None,
            scroll: gpui::ScrollHandle::new(),
            sub_scroll: gpui::ScrollHandle::new(),
        }
    }
}

#[derive(Clone)]
enum MenuEntry {
    Item {
        id: String,
        label: String,
        icon: Option<gpui_kit_assets::IconName>,
        shortcut: Option<&'static str>,
        checked: bool,
        disabled: bool,
        danger: bool,
        command: Command,
    },
    Submenu {
        id: String,
        label: String,
        icon: Option<gpui_kit_assets::IconName>,
        children: Vec<MenuEntry>,
    },
    Separator,
    /// Colour-dot rows (tag / folder colour) keep their custom
    /// rendering inside the same glass surface.
    ColorRow {
        is_tag: bool,
        current: Option<String>,
    },
    /// Entry-size slider row inside the 显示方式 submenu; like
    /// the colour rows it keeps the menu open while adjusting.
    ScaleRow {
        surface: EditSurface,
    },
}

impl MenuEntry {
    fn item(
        id: &str,
        label: impl Into<String>,
        icon: gpui_kit_assets::IconName,
        command: Command,
    ) -> Self {
        MenuEntry::Item {
            id: id.to_owned(),
            label: label.into(),
            icon: Some(icon),
            shortcut: None,
            checked: false,
            disabled: false,
            danger: false,
            command,
        }
    }

    fn shortcut(mut self, shortcut: &'static str) -> Self {
        if let MenuEntry::Item { shortcut: slot, .. } = &mut self {
            *slot = Some(shortcut);
        }
        self
    }

    fn disabled(mut self, disabled: bool) -> Self {
        if let MenuEntry::Item { disabled: slot, .. } = &mut self {
            *slot = disabled;
        }
        self
    }

    fn danger(mut self) -> Self {
        if let MenuEntry::Item { danger, .. } = &mut self {
            *danger = true;
        }
        self
    }

    fn checked(mut self, checked: bool) -> Self {
        if let MenuEntry::Item { checked: slot, .. } = &mut self {
            *slot = checked;
        }
        self
    }

    fn actionable(&self) -> bool {
        match self {
            MenuEntry::Item { disabled, .. } => !disabled,
            MenuEntry::Submenu { .. } => true,
            _ => false,
        }
    }
}

/// Margin kept between a menu panel and the window edge.
const MENU_MARGIN: f32 = 8.;

/// Slide a menu of `width`×`height` inside the viewport with an
/// 8px margin. Used for submenus, which stay next to their
/// parent row and only slide up when they would run off-screen.
pub fn clamp_menu_position(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    viewport_w: f32,
    viewport_h: f32,
) -> (f32, f32) {
    (
        x.min((viewport_w - width - MENU_MARGIN).max(MENU_MARGIN))
            .max(MENU_MARGIN),
        y.min((viewport_h - height - MENU_MARGIN).max(MENU_MARGIN))
            .max(MENU_MARGIN),
    )
}

/// Place a top-level menu anchored at the click point `(x, y)`,
/// macOS-style: it opens down/right from the click, but flips to
/// open upward (bottom edge at the click) when it does not fit
/// below, and leftward when it does not fit on the right. Only
/// when neither side fits (menu nearly window-sized) does it
/// slide-clamp inside the viewport.
pub fn flip_menu_position(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    viewport_w: f32,
    viewport_h: f32,
) -> (f32, f32) {
    let left = if x + width <= viewport_w - MENU_MARGIN {
        x
    } else if x - width >= MENU_MARGIN {
        x - width
    } else {
        (viewport_w - width - MENU_MARGIN).max(MENU_MARGIN)
    };
    let top = if y + height <= viewport_h - MENU_MARGIN {
        y
    } else if y - height >= MENU_MARGIN {
        y - height
    } else {
        (viewport_h - height - MENU_MARGIN).max(MENU_MARGIN)
    };
    (left.max(MENU_MARGIN), top.max(MENU_MARGIN))
}

/// Next actionable index from `current` in direction `delta`,
/// wrapping and skipping separators/labels/disabled items.
fn next_actionable(entries: &[MenuEntry], current: Option<usize>, delta: i32) -> Option<usize> {
    if entries.is_empty() {
        return None;
    }
    let len = entries.len() as i32;
    let mut index = current
        .map(|i| i as i32)
        .unwrap_or(if delta > 0 { -1 } else { 0 });
    for _ in 0..len {
        index = (index + delta).rem_euclid(len);
        if entries[index as usize].actionable() {
            return Some(index as usize);
        }
    }
    None
}

/// Panel width fits the widest row's text (the old fixed 272px
/// made short menus like 更多标题 absurdly wide): label estimate
/// (CJK ~14px, Latin ~7.5px at menu font size) + icon/check slot
/// + shortcut + submenu arrow + padding, clamped.
fn menu_text_width(text: &str) -> f32 {
    text.chars()
        .map(|ch| {
            if (ch as u32) >= 0x1100 {
                14.
            } else if ch == ' ' {
                4.
            } else {
                7.5
            }
        })
        .sum()
}

fn menu_panel_width(entries: &[MenuEntry]) -> f32 {
    let mut width = 148f32;
    for entry in entries {
        let row = match entry {
            MenuEntry::Item {
                label, shortcut, ..
            } => {
                52. + menu_text_width(label)
                    + shortcut.map_or(0., |held| 16. + menu_text_width(held))
            }
            MenuEntry::Submenu { label, .. } => 70. + menu_text_width(label),
            MenuEntry::ColorRow { .. } => 232.,
            MenuEntry::ScaleRow { .. } => 248.,
            MenuEntry::Separator => 0.,
        };
        width = width.max(row);
    }
    width.clamp(148., 300.)
}

/// Exact row metrics. Every row is a fixed height (never derived
/// from font line-height, which is ~1.618× the font size in GPUI
/// and made the old 34px-per-row estimate too small, so tall
/// menus opened near the bottom ran off-screen). With fixed
/// heights the panel height below is exact, so flipping/clamping
/// and the scroll cap can be trusted.
const MENU_ROW_H: f32 = 28.;
const MENU_SEPARATOR_H: f32 = 9.;
const MENU_PANEL_PAD: f32 = 6.;

fn menu_entry_height(entry: &MenuEntry) -> f32 {
    match entry {
        MenuEntry::Separator => MENU_SEPARATOR_H,
        // Label plus slider track.
        MenuEntry::ScaleRow { .. } => 46.,
        // Item, submenu parent and colour row are all one row.
        _ => MENU_ROW_H,
    }
}

/// Exact panel height for `entries`: rows plus panel padding and
/// the 1px border on both sides.
fn menu_panel_height(entries: &[MenuEntry]) -> f32 {
    entries.iter().map(menu_entry_height).sum::<f32>() + MENU_PANEL_PAD * 2. + 2.
}

impl EditorView {
    /// Entries for the currently open menu kind. Built fresh each
    /// frame so checked/disabled/count labels stay truthful.
    /// Wraps a chrome region so right-clicking it opens that
    /// region's own menu instead of the generic shell menu.
    pub(super) fn region_menu_wrap<E>(
        &self,
        kind: GlassMenuKind,
        element: E,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement
    where
        E: IntoElement + 'static,
    {
        // size_full + min_h_0, not just w_full: with an auto
        // height this wrapper grew to the music page's full
        // content height, so its overflow_y_scroll container
        // never actually overflowed — the panel was clipped by
        // the dock and the wheel did nothing.
        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.dispatch(
                        Command::GlassMenuAt(
                            kind.clone(),
                            event.position.x.as_f32(),
                            event.position.y.as_f32(),
                        ),
                        window,
                        cx,
                    );
                }),
            )
            .child(element)
            .into_any_element()
    }

    /// Wraps a dialog input so right-click opens the text menu
    /// (cut/copy/paste/…) for that field.
    pub(super) fn input_menu_wrap<E>(
        &self,
        name: &'static str,
        element: E,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement
    where
        E: IntoElement + 'static,
    {
        div()
            .w_full()
            .min_w_0()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.dispatch(
                        Command::GlassMenuAt(
                            GlassMenuKind::Input(TextTarget::Field(name)),
                            event.position.x.as_f32(),
                            event.position.y.as_f32(),
                        ),
                        window,
                        cx,
                    );
                }),
            )
            .child(element)
            .into_any_element()
    }

    fn glass_menu_entries(&self, kind: &GlassMenuKind, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        use gpui_kit_assets::IconName as I;
        match kind {
            GlassMenuKind::File(target) => self.file_menu_entries(target, cx),
            GlassMenuKind::PreviewBlock(index) => vec![
                MenuEntry::item(
                    "glass-preview-edit",
                    t("编辑这一段"),
                    I::Pencil,
                    Command::EditPreviewBlock(*index, None),
                ),
                MenuEntry::Separator,
                MenuEntry::item(
                    "glass-preview-highlight",
                    t("添加高亮"),
                    I::Highlighter,
                    Command::AnnotateBlock(*index, AnnotateKind::Highlight),
                )
                .shortcut("Ctrl+Alt+H"),
                MenuEntry::item(
                    "glass-preview-comment",
                    t("添加评论"),
                    I::MessageSquare,
                    Command::AnnotateBlock(*index, AnnotateKind::Comment),
                )
                .shortcut("Ctrl+Alt+M"),
                MenuEntry::item(
                    "glass-preview-bookmark",
                    t("添加书签"),
                    I::Bookmark,
                    Command::AnnotateBlock(*index, AnnotateKind::Bookmark),
                )
                .shortcut("Ctrl+Alt+B"),
                MenuEntry::Separator,
                MenuEntry::item(
                    "glass-preview-block-undo",
                    t("撤销"),
                    I::Undo,
                    Command::UndoDoc,
                )
                .shortcut("Ctrl+Z"),
                MenuEntry::item(
                    "glass-preview-block-redo",
                    t("重做"),
                    I::Redo,
                    Command::RedoDoc,
                )
                .shortcut("Ctrl+Y"),
                MenuEntry::Separator,
                MenuEntry::item(
                    "glass-preview-history",
                    t("段落历史"),
                    I::Clock,
                    Command::BlockHistory(*index),
                ),
            ],
            GlassMenuKind::MoreHeadings => vec![
                MenuEntry::item(
                    "glass-heading-4",
                    t("四级标题"),
                    I::Heading,
                    Command::FormatHeading(4),
                ),
                MenuEntry::item(
                    "glass-heading-5",
                    t("五级标题"),
                    I::Heading,
                    Command::FormatHeading(5),
                ),
                MenuEntry::item(
                    "glass-heading-6",
                    t("六级标题"),
                    I::Heading,
                    Command::FormatHeading(6),
                ),
            ],

            GlassMenuKind::ImageRatio(index) => [25u16, 50, 75, 100, 125, 150, 175, 200]
                .into_iter()
                .map(|percent| {
                    MenuEntry::item(
                        &format!("glass-image-ratio-{percent}"),
                        format!("{percent}%"),
                        I::Image,
                        Command::ImageResize(*index, percent),
                    )
                })
                .collect(),
            GlassMenuKind::SettingsChoice(which) => {
                let settings = self.shared.settings();
                match which {
                    0 => [
                        (0u8, eirvan_settings::AnimationMode::Full),
                        (1, eirvan_settings::AnimationMode::Reduced),
                        (2, eirvan_settings::AnimationMode::Off),
                    ]
                    .into_iter()
                    .map(|(value, mode)| {
                        MenuEntry::item(
                            &format!("glass-anim-{value}"),
                            mode.label(),
                            I::Sparkles,
                            Command::SetAnimationMode(value),
                        )
                        .checked(settings.animation_mode == mode)
                    })
                    .collect(),
                    1 => [
                        (0u8, eirvan_settings::WindowGlass::Off),
                        (1, eirvan_settings::WindowGlass::Mica),
                        (2, eirvan_settings::WindowGlass::MicaAlt),
                        (3, eirvan_settings::WindowGlass::Acrylic),
                    ]
                    .into_iter()
                    .map(|(value, glass)| {
                        MenuEntry::item(
                            &format!("glass-window-glass-{value}"),
                            glass.label(),
                            I::Layers,
                            Command::SetWindowGlass(value),
                        )
                        .checked(settings.window_glass == glass)
                    })
                    .collect(),
                    2 => [10u32, 30, 60, 120, 300]
                        .into_iter()
                        .map(|secs| {
                            MenuEntry::item(
                                &format!("glass-autosave-{secs}"),
                                if secs < 60 {
                                    format!("{secs} 秒")
                                } else {
                                    format!("{} 分钟", secs / 60)
                                },
                                I::Save,
                                Command::SetAutoSaveInterval(secs),
                            )
                            .checked(settings.clamped_auto_save_interval() == secs)
                        })
                        .collect(),
                    _ => eirvan_settings::WindowControlStyle::ALL
                        .into_iter()
                        .enumerate()
                        .map(|(value, style)| {
                            MenuEntry::item(
                                &format!("glass-window-controls-{value}"),
                                style.label(),
                                I::AppWindow,
                                Command::SetWindowControlStyle(style),
                            )
                            .checked(settings.window_control_style == style)
                        })
                        .collect(),
                }
            }
            GlassMenuKind::Callouts => self
                .shared
                .settings()
                .callouts
                .iter()
                .map(|(id, title, _)| {
                    MenuEntry::item(
                        &format!("glass-callout-{id}"),
                        title.clone(),
                        I::MessageSquare,
                        Command::CalloutInsert(id.clone()),
                    )
                })
                .collect(),
            GlassMenuKind::PreviewBlank => vec![
                MenuEntry::item(
                    "glass-preview-add",
                    t("在文末继续写"),
                    I::Plus,
                    Command::AddPreviewBlock,
                ),
                MenuEntry::item(
                    "glass-preview-insert",
                    t("插入文件…"),
                    I::Paperclip,
                    Command::InsertFile,
                )
                .shortcut("Ctrl+Shift+I"),
                MenuEntry::Separator,
                MenuEntry::item("glass-preview-undo", t("撤销"), I::Undo, Command::UndoDoc)
                    .shortcut("Ctrl+Z"),
                MenuEntry::item("glass-preview-redo", t("重做"), I::Redo, Command::RedoDoc)
                    .shortcut("Ctrl+Y"),
                MenuEntry::Separator,
                MenuEntry::item(
                    "glass-preview-mode",
                    t("切换源码/预览模式"),
                    I::Eye,
                    Command::ToggleMode,
                ),
                MenuEntry::item(
                    "glass-preview-focus",
                    t("专注模式"),
                    I::Eye,
                    Command::ToggleFocusMode,
                )
                .shortcut("Ctrl+Alt+F")
                .checked(self.focus_mode),
            ],
            GlassMenuKind::Editor => {
                let mut entries = self.text_menu_entries(TextTarget::Editor, cx);
                entries.push(MenuEntry::Separator);
                entries.push(
                    MenuEntry::item(
                        "glass-editor-highlight",
                        t("添加高亮"),
                        I::Highlighter,
                        Command::Annotate(AnnotateKind::Highlight),
                    )
                    .shortcut("Ctrl+Alt+H"),
                );
                entries.push(
                    MenuEntry::item(
                        "glass-editor-comment",
                        t("添加评论"),
                        I::MessageSquare,
                        Command::Annotate(AnnotateKind::Comment),
                    )
                    .shortcut("Ctrl+Alt+M"),
                );
                entries.push(
                    MenuEntry::item(
                        "glass-editor-bookmark",
                        t("添加书签"),
                        I::Bookmark,
                        Command::Annotate(AnnotateKind::Bookmark),
                    )
                    .shortcut("Ctrl+Alt+B"),
                );
                entries.push(MenuEntry::Separator);
                entries.push(
                    MenuEntry::item(
                        "glass-editor-insert",
                        t("插入文件…"),
                        I::Paperclip,
                        Command::InsertFile,
                    )
                    .shortcut("Ctrl+Shift+I"),
                );
                entries.push(
                    MenuEntry::item(
                        "glass-editor-version",
                        t("记录版本"),
                        I::ArchiveRestore,
                        Command::SaveVersion,
                    )
                    .shortcut("Ctrl+Alt+S"),
                );
                entries.push(
                    MenuEntry::item(
                        "glass-editor-history",
                        t("时光机"),
                        I::Clock,
                        Command::ToggleHistory,
                    )
                    .shortcut("Ctrl+H"),
                );
                entries.push(MenuEntry::Separator);
                entries.push(
                    MenuEntry::item(
                        "glass-editor-export-pdf",
                        t("导出 PDF…"),
                        I::FileText,
                        Command::ExportPdf,
                    )
                    .shortcut("Ctrl+Shift+P"),
                );
                entries.push(
                    MenuEntry::item(
                        "glass-editor-export-docx",
                        t("导出 Word 文档…"),
                        I::FileText,
                        Command::ExportDocx,
                    )
                    .shortcut("Ctrl+Alt+D"),
                );
                entries.push(
                    MenuEntry::item(
                        "glass-editor-presentation",
                        t("演示模式"),
                        I::Eye,
                        Command::TogglePresentation,
                    )
                    .shortcut("F5"),
                );
                entries.push(
                    MenuEntry::item(
                        "glass-editor-focus",
                        t("专注模式"),
                        I::Eye,
                        Command::ToggleFocusMode,
                    )
                    .shortcut("Ctrl+Alt+F")
                    .checked(self.focus_mode),
                );
                entries.push(
                    MenuEntry::item(
                        "glass-editor-word-goal",
                        t("字数目标…"),
                        I::ListChecks,
                        Command::OpenWordGoal,
                    )
                    .shortcut("Ctrl+Shift+G"),
                );
                entries.push(
                    MenuEntry::item(
                        "glass-editor-quick-capture",
                        t("快速速记"),
                        I::Pencil,
                        Command::QuickCapture,
                    )
                    .shortcut("Ctrl+Alt+N"),
                );
                entries.push(MenuEntry::Separator);
                entries.push(
                    MenuEntry::item(
                        "glass-editor-ocr",
                        t("图片 OCR 识别文字…"),
                        I::ScanText,
                        Command::OcrImage,
                    )
                    .shortcut("Ctrl+Alt+O"),
                );
                entries.push(
                    MenuEntry::item(
                        "glass-editor-webdav-sync",
                        t("WebDAV 双向同步"),
                        I::CloudSync,
                        Command::WebDavSync(eirvan_sync::SyncMode::TwoWay),
                    )
                    .shortcut("Ctrl+Alt+Y"),
                );
                entries.push(
                    MenuEntry::item(
                        "glass-editor-find-replace",
                        t("查找和替换…"),
                        I::Search,
                        Command::OpenFindReplace,
                    )
                    .shortcut("Ctrl+Shift+R"),
                );
                entries.push(MenuEntry::Separator);
                entries.push(self.knowledge_submenu());
                entries
            }
            GlassMenuKind::Input(target) => self.text_menu_entries(*target, cx),
            GlassMenuKind::Tab(index) => {
                let index = (*index).min(self.tabs.len().saturating_sub(1));
                vec![
                    MenuEntry::item(
                        "glass-tab-activate",
                        t("打开"),
                        I::FileText,
                        Command::ActivateTab(index),
                    ),
                    MenuEntry::item(
                        "glass-tab-save",
                        t("保存"),
                        I::Save,
                        Command::SaveTabAt(index),
                    )
                    .shortcut("Ctrl+S"),
                    MenuEntry::Separator,
                    MenuEntry::item(
                        "glass-tab-detach",
                        t("把当前标签页拖出为独立窗口"),
                        I::ExternalLink,
                        Command::DetachTabAt(index),
                    )
                    .shortcut("Ctrl+Shift+D")
                    .disabled(self.tabs.len() < 2),
                    MenuEntry::Separator,
                    MenuEntry::item(
                        "glass-tab-close",
                        t("关闭标签页"),
                        I::Close,
                        Command::CloseTabAt(index),
                    )
                    .shortcut("Ctrl+W"),
                    MenuEntry::item(
                        "glass-tab-close-others",
                        t("关闭其他标签页"),
                        I::X,
                        Command::CloseOtherTabs(index),
                    )
                    .disabled(self.tabs.len() < 2),
                ]
            }
            GlassMenuKind::FolderTab => vec![
                MenuEntry::item(
                    "glass-folder-activate",
                    t("打开"),
                    I::FolderOpen,
                    Command::ActivateFolderTab,
                ),
                MenuEntry::item(
                    "glass-folder-refresh",
                    t("刷新"),
                    I::RefreshCw,
                    Command::RefreshTree,
                ),
                MenuEntry::Separator,
                MenuEntry::item(
                    "glass-folder-close",
                    t("关闭文件夹标签页"),
                    I::Close,
                    Command::CloseFolderTab,
                ),
            ],
            GlassMenuKind::Settings => vec![
                MenuEntry::item(
                    "glass-settings-theme",
                    t("主题设置"),
                    I::Palette,
                    Command::OpenThemeSettings,
                ),
                MenuEntry::item(
                    "glass-settings-language",
                    t("语言设置"),
                    I::Globe,
                    Command::OpenThemeSettings,
                ),
                MenuEntry::item(
                    "glass-settings-plugin",
                    t("插件设置"),
                    I::Puzzle,
                    Command::OpenPluginSettings,
                ),
                MenuEntry::item(
                    "glass-settings-theme-store",
                    t("主题商店"),
                    I::Palette,
                    Command::OpenThemeStore,
                ),
                MenuEntry::item(
                    "glass-settings-plugin-store",
                    t("插件商店"),
                    I::Puzzle,
                    Command::OpenPluginStore,
                ),
                MenuEntry::item(
                    "glass-settings-ambient",
                    t("氛围音"),
                    I::Music,
                    Command::ToggleAmbient,
                )
                .checked(self.music_playing()),
                MenuEntry::Separator,
                MenuEntry::item(
                    "glass-settings-export-data",
                    t("导出用户数据"),
                    I::Download,
                    Command::ExportUserData,
                ),
                MenuEntry::item(
                    "glass-settings-import-data",
                    t("导入用户数据…"),
                    I::Download,
                    Command::ImportUserData,
                ),
                MenuEntry::item(
                    "glass-settings-crash-log",
                    t("导出崩溃日志包"),
                    I::Download,
                    Command::ExportCrashLog,
                ),
                MenuEntry::Separator,
                MenuEntry::item(
                    "glass-settings-webdav-sync",
                    t("WebDAV 双向同步"),
                    I::CloudSync,
                    Command::WebDavSync(eirvan_sync::SyncMode::TwoWay),
                )
                .shortcut("Ctrl+Alt+Y"),
                MenuEntry::item(
                    "glass-settings-ocr",
                    t("图片 OCR 识别文字…"),
                    I::ScanText,
                    Command::OcrImage,
                )
                .shortcut("Ctrl+Alt+O"),
                MenuEntry::item(
                    "glass-settings-updates",
                    t("检查更新"),
                    I::RefreshCw,
                    Command::CheckUpdates,
                ),
                MenuEntry::item(
                    "glass-settings-guide",
                    t("用户手册"),
                    I::BookOpen,
                    Command::OpenGuide,
                ),
            ],
            GlassMenuKind::Guide => vec![
                MenuEntry::item(
                    "glass-guide-next",
                    t("下一页"),
                    I::ChevronRight,
                    Command::GuideNext,
                ),
                MenuEntry::item(
                    "glass-guide-prev",
                    t("上一页"),
                    I::ChevronLeft,
                    Command::GuidePrev,
                ),
                MenuEntry::item(
                    "glass-guide-sound",
                    t("翻书声"),
                    I::Volume2,
                    Command::GuideToggleSound,
                )
                .checked(self.shared.settings().guide_page_sound),
                MenuEntry::Separator,
                MenuEntry::item(
                    "glass-guide-close",
                    t("关闭"),
                    I::Close,
                    Command::GuideClose,
                )
                .shortcut("Esc"),
            ],
            GlassMenuKind::Ribbon => vec![
                MenuEntry::item(
                    "glass-ribbon-pin",
                    t("固定功能区"),
                    I::Pin,
                    Command::ToggleRibbonPin,
                )
                .checked(self.shared.settings().ribbon_pinned),
                MenuEntry::Separator,
                MenuEntry::item(
                    "glass-ribbon-theme-store",
                    t("主题商店"),
                    I::Palette,
                    Command::OpenThemeStore,
                ),
                MenuEntry::item(
                    "glass-ribbon-settings",
                    t("设置"),
                    I::Settings,
                    Command::OpenSettings,
                ),
                MenuEntry::item(
                    "glass-ribbon-guide",
                    t("用户手册"),
                    I::BookOpen,
                    Command::OpenGuide,
                ),
            ],
            GlassMenuKind::StatusBar => vec![
                MenuEntry::item(
                    "glass-status-mode",
                    t("切换源码/预览模式"),
                    I::Eye,
                    Command::ToggleMode,
                ),
                MenuEntry::item(
                    "glass-status-word-goal",
                    t("字数目标…"),
                    I::ListChecks,
                    Command::OpenWordGoal,
                )
                .shortcut("Ctrl+Shift+G"),
                MenuEntry::item(
                    "glass-status-calendar",
                    t("日历与写作热力图"),
                    I::CalendarDays,
                    Command::OpenCalendar,
                )
                .shortcut("Ctrl+Alt+C"),
                MenuEntry::Separator,
                MenuEntry::item(
                    "glass-status-ambient",
                    t("氛围音"),
                    I::Music,
                    Command::ToggleAmbient,
                )
                .checked(self.music_playing()),
                MenuEntry::item(
                    "glass-status-focus",
                    t("专注模式"),
                    I::Eye,
                    Command::ToggleFocusMode,
                )
                .shortcut("Ctrl+Alt+F")
                .checked(self.focus_mode),
                MenuEntry::Separator,
                MenuEntry::item(
                    "glass-status-account",
                    t("账号"),
                    I::CircleUser,
                    Command::OpenAccount,
                ),
                MenuEntry::item(
                    "glass-status-updates",
                    t("检查更新"),
                    I::RefreshCw,
                    Command::CheckUpdates,
                ),
                MenuEntry::item(
                    "glass-status-settings",
                    t("设置"),
                    I::Settings,
                    Command::OpenSettings,
                ),
            ],
            GlassMenuKind::Music => vec![
                MenuEntry::item(
                    "glass-music-toggle",
                    if self.music_playing() {
                        t("暂停")
                    } else {
                        t("播放")
                    },
                    I::Play,
                    Command::MusicTogglePlay,
                ),
                MenuEntry::item(
                    "glass-music-next",
                    t("下一首"),
                    I::SkipForward,
                    Command::MusicNext,
                ),
                MenuEntry::item(
                    "glass-music-prev",
                    t("上一首"),
                    I::SkipBack,
                    Command::MusicPrev,
                ),
                MenuEntry::item("glass-music-stop", t("停止"), I::Square, Command::MusicStop),
                MenuEntry::Separator,
                MenuEntry::item(
                    "glass-music-new",
                    t("新建歌单"),
                    I::Plus,
                    Command::MusicNewPlaylist,
                ),
                MenuEntry::item(
                    "glass-music-import",
                    t("导入歌曲"),
                    I::Import,
                    Command::MusicImportSongs,
                ),
                MenuEntry::item(
                    "glass-music-restore",
                    t("恢复内置氛围音"),
                    I::RotateCcw,
                    Command::MusicRestoreBuiltin,
                ),
            ],
            GlassMenuKind::Panel(kind) => {
                let kind = *kind;
                let mut entries = vec![MenuEntry::item(
                    "glass-panel-minimize",
                    t("缩小工作区"),
                    I::Minus,
                    Command::MinimizePanel(kind),
                )];
                if kind == PanelKind::Pomodoro {
                    entries.push(
                        MenuEntry::item(
                            "glass-panel-float",
                            t("番茄钟悬浮"),
                            I::PictureInPicture2,
                            Command::PomodoroFloatToggle,
                        )
                        .checked(self.pomodoro_floating),
                    );
                }
                entries.push(MenuEntry::Separator);
                entries.push(MenuEntry::item(
                    "glass-panel-close",
                    t("关闭工作区"),
                    I::Close,
                    Command::ClosePanel(kind),
                ));
                entries
            }
            GlassMenuKind::Workspace(kind) => {
                let kind = *kind;
                let mut entries = vec![
                    MenuEntry::item(
                        "glass-workspace-open",
                        t("打开工作区"),
                        I::PanelLeft,
                        Command::SideWorkspaceIcon(kind),
                    ),
                    MenuEntry::item(
                        "glass-workspace-minimize",
                        t("缩小工作区"),
                        I::Minus,
                        Command::MinimizePanel(kind),
                    ),
                ];
                if kind == PanelKind::Pomodoro {
                    entries.push(
                        MenuEntry::item(
                            "glass-workspace-float",
                            t("番茄钟悬浮"),
                            I::PictureInPicture2,
                            Command::PomodoroFloatToggle,
                        )
                        .checked(self.pomodoro_floating),
                    );
                }
                entries.push(MenuEntry::Separator);
                entries.push(MenuEntry::item(
                    "glass-workspace-close",
                    t("关闭工作区"),
                    I::Close,
                    Command::ClosePanel(kind),
                ));
                entries
            }
            GlassMenuKind::Shell => vec![
                MenuEntry::item("glass-shell-new", t("新建"), I::FilePlus, Command::New)
                    .shortcut("Ctrl+N"),
                MenuEntry::item("glass-shell-open", t("打开…"), I::FolderOpen, Command::Open)
                    .shortcut("Ctrl+O"),
                MenuEntry::item("glass-shell-save", t("保存"), I::Save, Command::Save)
                    .shortcut("Ctrl+S"),
                MenuEntry::Separator,
                MenuEntry::item(
                    "glass-shell-export-pdf",
                    t("导出 PDF…"),
                    I::FileText,
                    Command::ExportPdf,
                )
                .shortcut("Ctrl+Shift+P"),
                MenuEntry::item(
                    "glass-shell-export-docx",
                    t("导出 Word 文档…"),
                    I::FileText,
                    Command::ExportDocx,
                )
                .shortcut("Ctrl+Alt+D"),
                MenuEntry::item(
                    "glass-shell-presentation",
                    t("演示模式"),
                    I::Eye,
                    Command::TogglePresentation,
                )
                .shortcut("F5"),
                MenuEntry::item(
                    "glass-shell-focus",
                    t("专注模式"),
                    I::Eye,
                    Command::ToggleFocusMode,
                )
                .shortcut("Ctrl+Alt+F")
                .checked(self.focus_mode),
                MenuEntry::item(
                    "glass-shell-word-goal",
                    t("字数目标…"),
                    I::ListChecks,
                    Command::OpenWordGoal,
                )
                .shortcut("Ctrl+Shift+G"),
                MenuEntry::item(
                    "glass-shell-quick-capture",
                    t("快速速记"),
                    I::Pencil,
                    Command::QuickCapture,
                )
                .shortcut("Ctrl+Alt+N"),
                MenuEntry::item(
                    "glass-shell-ocr",
                    t("图片 OCR 识别文字…"),
                    I::ScanText,
                    Command::OcrImage,
                )
                .shortcut("Ctrl+Alt+O"),
                MenuEntry::item(
                    "glass-shell-webdav-sync",
                    t("WebDAV 双向同步"),
                    I::CloudSync,
                    Command::WebDavSync(eirvan_sync::SyncMode::TwoWay),
                )
                .shortcut("Ctrl+Alt+Y"),
                self.knowledge_submenu(),
                MenuEntry::Separator,
                MenuEntry::item(
                    "glass-shell-mode",
                    t("切换源码/预览模式"),
                    I::Eye,
                    Command::ToggleMode,
                ),
                MenuEntry::item(
                    "glass-shell-left",
                    t("左侧工作区"),
                    I::PanelLeft,
                    Command::ToggleLeftWorkspace,
                )
                .shortcut("Ctrl+B")
                .checked(self.left_desired),
                MenuEntry::item(
                    "glass-shell-right",
                    t("右侧工作区"),
                    I::PanelRight,
                    Command::ToggleRightWorkspace,
                )
                .shortcut("Ctrl+Shift+B")
                .checked(self.right_desired),
                MenuEntry::Separator,
                MenuEntry::item(
                    "glass-shell-library",
                    t("文档库"),
                    I::Library,
                    Command::OpenDocumentLibrary,
                ),
                MenuEntry::item(
                    "glass-shell-theme-store",
                    t("主题商店"),
                    I::Palette,
                    Command::OpenThemeStore,
                ),
                MenuEntry::item(
                    "glass-shell-plugin-store",
                    t("插件商店"),
                    I::Puzzle,
                    Command::OpenPluginStore,
                ),
                MenuEntry::item(
                    "glass-shell-ambient",
                    t("氛围音"),
                    I::Music,
                    Command::ToggleAmbient,
                )
                .checked(self.music_playing()),
                MenuEntry::item(
                    "glass-shell-animation",
                    t("动画效果"),
                    I::Sparkles,
                    Command::CycleAnimationMode,
                )
                .checked(self.shared.settings().animation_mode.enabled()),
                MenuEntry::item(
                    "glass-shell-settings",
                    t("设置…"),
                    I::Settings,
                    Command::OpenSettings,
                ),
                MenuEntry::item(
                    "glass-shell-guide",
                    t("用户手册"),
                    I::BookOpen,
                    Command::OpenGuide,
                ),
            ],
        }
    }

    fn text_menu_entries(&self, target: TextTarget, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        use gpui_kit_assets::IconName as I;
        // Selection state drives Cut/Copy enablement, like the
        // component menu did via its capabilities.
        let has_selection = match target {
            TextTarget::Editor => !self.tab().editor.read(cx).selected_value().is_empty(),
            TextTarget::BlockEditor => !self.block_editor.read(cx).selected_value().is_empty(),
            TextTarget::ToolSearch => !self.tool_search.read(cx).selected_value().is_empty(),
            TextTarget::FileSearch => !self.file_search.read(cx).selected_value().is_empty(),
            TextTarget::Name => !self.name_input.read(cx).selected_value().is_empty(),
            TextTarget::Annotation => !self.annotation_input.read(cx).selected_value().is_empty(),
            TextTarget::Password(_) => false,
            TextTarget::Field(name) => match name {
                "clip-url" => !self.clip_url_input.read(cx).selected_value().is_empty(),
                "clip-paste" => !self.clip_paste_input.read(cx).selected_value().is_empty(),
                "music-link" => !self.music_link_input.read(cx).selected_value().is_empty(),
                "theme-store-search" => {
                    !self.theme_store_search.read(cx).selected_value().is_empty()
                }
                "find" => !self.find_input.read(cx).selected_value().is_empty(),
                "replace" => !self.replace_input.read(cx).selected_value().is_empty(),
                _ => false,
            },
        };
        let masked = matches!(target, TextTarget::Password(_));
        let mut entries = vec![
            MenuEntry::item(
                "glass-text-undo",
                t("撤销"),
                I::Undo,
                Command::TextOp(target, TextOpKind::Undo),
            )
            .shortcut("Ctrl+Z"),
            MenuEntry::item(
                "glass-text-redo",
                t("重做"),
                I::Redo,
                Command::TextOp(target, TextOpKind::Redo),
            )
            .shortcut("Ctrl+Y"),
            MenuEntry::Separator,
            MenuEntry::item(
                "glass-text-cut",
                t("剪切"),
                I::Scissors,
                Command::TextOp(target, TextOpKind::Cut),
            )
            .shortcut("Ctrl+X")
            .disabled(!has_selection || masked),
            MenuEntry::item(
                "glass-text-copy",
                t("复制"),
                I::Copy,
                Command::TextOp(target, TextOpKind::Copy),
            )
            .shortcut("Ctrl+C")
            .disabled(!has_selection || masked),
            MenuEntry::item(
                "glass-text-paste",
                t("粘贴"),
                I::ClipboardPaste,
                Command::TextOp(target, TextOpKind::Paste),
            )
            .shortcut("Ctrl+V"),
            MenuEntry::Separator,
            MenuEntry::item(
                "glass-text-select-all",
                t("全选"),
                I::ListChecks,
                Command::TextOp(target, TextOpKind::SelectAll),
            )
            .shortcut("Ctrl+A"),
        ];
        if target == TextTarget::Editor {
            entries.push(
                MenuEntry::item(
                    "glass-text-find",
                    t("查找"),
                    I::Search,
                    Command::TextOp(target, TextOpKind::Find),
                )
                .shortcut("Ctrl+F"),
            );
        }
        // Markdown format submenu on the two document surfaces
        // (source editor + preview focus paragraph); plain inputs
        // (search/name/password) do not get formatting.
        if matches!(target, TextTarget::Editor | TextTarget::BlockEditor) {
            entries.push(MenuEntry::Separator);
            entries.push(self.format_submenu());
            entries.push(self.insert_submenu());
        }
        entries
    }

    /// 知识工具 submenu: mind map, wiki links, backlinks, graph,
    /// clipboard history, read aloud, QR share — same commands as
    /// menu bar / ribbon / shortcuts / tool search.
    fn knowledge_submenu(&self) -> MenuEntry {
        use gpui_kit_assets::IconName as I;
        MenuEntry::Submenu {
            id: "glass-knowledge".to_owned(),
            label: t("知识工具").to_owned(),
            icon: Some(I::Network),
            children: vec![
                MenuEntry::item(
                    "glass-knowledge-mind-map",
                    t("思维导图"),
                    I::Network,
                    Command::OpenMindMap,
                )
                .shortcut("Ctrl+Shift+M"),
                MenuEntry::item(
                    "glass-knowledge-graph",
                    t("图谱视图"),
                    I::Waypoints,
                    Command::OpenGraph,
                )
                .shortcut("Ctrl+Alt+G"),
                MenuEntry::item(
                    "glass-knowledge-wiki",
                    t("插入双向链接"),
                    I::Link2,
                    Command::InsertWikiLink,
                )
                .shortcut("Ctrl+Alt+K"),
                MenuEntry::item(
                    "glass-knowledge-backlinks",
                    t("反向链接"),
                    I::Link2,
                    Command::OpenBacklinks,
                )
                .shortcut("Ctrl+Alt+J"),
                MenuEntry::Separator,
                MenuEntry::item(
                    "glass-knowledge-clipboard",
                    t("剪贴板历史"),
                    I::ClipboardList,
                    Command::OpenClipboardHistory,
                )
                .shortcut("Ctrl+Shift+V"),
                MenuEntry::item(
                    "glass-knowledge-speech",
                    t("朗读"),
                    I::Speech,
                    Command::OpenSpeech,
                )
                .shortcut("Ctrl+Alt+R"),
                MenuEntry::Separator,
                MenuEntry::item(
                    "glass-knowledge-pomodoro",
                    t("番茄钟"),
                    I::Timer,
                    Command::OpenPomodoro,
                )
                .shortcut("Ctrl+Alt+Shift+T"),
                MenuEntry::item(
                    "glass-knowledge-clip",
                    t("网页剪藏…"),
                    I::Globe,
                    Command::OpenWebClip,
                )
                .shortcut("Ctrl+Alt+W"),
                MenuEntry::item(
                    "glass-knowledge-calendar",
                    t("日历与写作热力图"),
                    I::CalendarDays,
                    Command::OpenCalendar,
                )
                .shortcut("Ctrl+Alt+C"),
                MenuEntry::item(
                    "glass-knowledge-tags",
                    t("标签"),
                    I::Tags,
                    Command::OpenTags,
                )
                .shortcut("Ctrl+Shift+T"),
                MenuEntry::item(
                    "glass-knowledge-share",
                    t("加密分享当前文档…"),
                    I::LockKeyhole,
                    Command::OpenEncryptedShare,
                )
                .shortcut("Ctrl+Alt+E"),
                MenuEntry::Separator,
                MenuEntry::item(
                    "glass-knowledge-ai",
                    t("AI 续写/润色"),
                    I::Sparkles,
                    Command::OpenAiWriting,
                )
                .shortcut("Ctrl+Alt+Shift+A"),
                MenuEntry::item(
                    "glass-knowledge-templates",
                    t("模板库"),
                    I::LayoutTemplate,
                    Command::OpenTemplates,
                )
                .shortcut("Ctrl+Alt+Shift+M"),
                MenuEntry::item(
                    "glass-knowledge-full-search",
                    t("全文搜索"),
                    I::Search,
                    Command::OpenFullSearch,
                )
                .shortcut("Ctrl+Alt+Shift+F"),
                MenuEntry::item(
                    "glass-knowledge-recent",
                    t("最近编辑"),
                    I::Clock,
                    Command::OpenRecentEdits,
                )
                .shortcut("Ctrl+Alt+Shift+R"),
                MenuEntry::item(
                    "glass-knowledge-favorites",
                    t("收藏夹"),
                    I::Star,
                    Command::OpenFavorites,
                )
                .shortcut("Ctrl+Alt+Shift+B"),
                MenuEntry::item(
                    "glass-knowledge-split",
                    t("分屏对照"),
                    I::Columns2,
                    Command::OpenSplitCompare,
                )
                .shortcut("Ctrl+Alt+Shift+C"),
                MenuEntry::Separator,
                MenuEntry::item(
                    "glass-knowledge-todo",
                    t("待办汇总"),
                    I::ListChecks,
                    Command::OpenTodoSummary,
                )
                .shortcut("Ctrl+Alt+Shift+D"),
                MenuEntry::item(
                    "glass-knowledge-citations",
                    t("引用库"),
                    I::BookOpen,
                    Command::OpenCitations,
                )
                .shortcut("Ctrl+Alt+Shift+I"),
                MenuEntry::item(
                    "glass-knowledge-image-compress",
                    t("图片压缩…"),
                    I::Image,
                    Command::OpenImageCompress,
                )
                .shortcut("Ctrl+Alt+Shift+P"),
                MenuEntry::item(
                    "glass-knowledge-night-eye",
                    t("夜间护眼"),
                    I::Moon,
                    Command::ToggleNightEye,
                )
                .shortcut("Ctrl+Alt+Shift+N")
                .checked(self.shared.settings().night_eye_enabled),
                MenuEntry::item(
                    "glass-knowledge-session-restore",
                    t("启动恢复"),
                    I::RotateCcw,
                    Command::ToggleSessionRestore,
                )
                .shortcut("Ctrl+Alt+Shift+S")
                .checked(self.shared.settings().session_restore_enabled),
                MenuEntry::Separator,
                MenuEntry::item(
                    "glass-knowledge-packs",
                    t("资源包"),
                    I::Package,
                    Command::OpenResourcePacks,
                )
                .shortcut("Ctrl+Alt+Shift+K"),
                MenuEntry::item(
                    "glass-knowledge-lookup",
                    t("查词 / 翻译选中文字"),
                    I::Languages,
                    Command::OpenLookup,
                )
                .shortcut("Ctrl+Alt+Shift+L"),
                MenuEntry::item(
                    "glass-knowledge-drafts",
                    t("草稿箱"),
                    I::Inbox,
                    Command::OpenDraftBox,
                )
                .shortcut("Ctrl+Alt+Shift+G"),
                MenuEntry::item(
                    "glass-knowledge-reading",
                    t("阅读模式"),
                    I::BookOpen,
                    Command::ToggleReadingMode,
                )
                .shortcut("Ctrl+Alt+Shift+E")
                .checked(self.reading_mode),
                MenuEntry::item(
                    "glass-knowledge-typography",
                    t("字号 / 行距"),
                    I::ALargeSmall,
                    Command::OpenTypography,
                )
                .shortcut("Ctrl+Alt+Shift+Z"),
                MenuEntry::item(
                    "glass-knowledge-doc-props",
                    t("文档属性"),
                    I::Info,
                    Command::OpenDocProperties,
                )
                .shortcut("Ctrl+Alt+Shift+H"),
                MenuEntry::item(
                    "glass-knowledge-batch",
                    t("批量操作"),
                    I::Layers,
                    Command::OpenBatchOps,
                )
                .shortcut("Ctrl+Alt+Shift+X"),
                MenuEntry::item(
                    "glass-knowledge-phrases",
                    t("快捷短语"),
                    I::Zap,
                    Command::OpenPhrases,
                )
                .shortcut("Ctrl+Alt+Shift+V"),
                MenuEntry::Separator,
                MenuEntry::item(
                    "glass-plus-dark-schedule",
                    t("深色定时"),
                    I::SunMoon,
                    Command::ToggleDarkSchedule,
                )
                .shortcut("Ctrl+Alt+Shift+U")
                .checked(self.shared.settings().dark_schedule_enabled),
                MenuEntry::item(
                    "glass-plus-fonts",
                    t("字体"),
                    I::Type,
                    Command::OpenFontManager,
                )
                .shortcut("Ctrl+Alt+Shift+J"),
                MenuEntry::item(
                    "glass-plus-print",
                    t("打印排版预览"),
                    I::Printer,
                    Command::OpenPrintPreview,
                )
                .shortcut("Ctrl+P"),
                MenuEntry::item(
                    "glass-plus-keybindings",
                    t("快捷键自定义"),
                    I::Keyboard,
                    Command::OpenKeybindings,
                )
                .shortcut("Ctrl+Alt+Shift+Y"),
                MenuEntry::item(
                    "glass-plus-snapshots",
                    t("工作区快照"),
                    I::Camera,
                    Command::OpenSnapshots,
                )
                .shortcut("Ctrl+Alt+Shift+O"),
                MenuEntry::item(
                    "glass-plus-notifications",
                    t("通知中心"),
                    I::BellRing,
                    Command::OpenNotifications,
                )
                .shortcut("Ctrl+Alt+Shift+Q"),
                MenuEntry::Separator,
                MenuEntry::item(
                    "glass-van-password",
                    t("给 .van 设置密码"),
                    I::FileLock,
                    Command::OpenVanPassword,
                )
                .shortcut("Ctrl+Alt+V"),
                MenuEntry::item(
                    "glass-watermark",
                    t("水印导出"),
                    I::Stamp,
                    Command::OpenWatermarkExport,
                )
                .shortcut("Ctrl+Alt+Shift+W"),
                MenuEntry::item(
                    "glass-word-chart",
                    t("字数统计图表"),
                    I::ChartColumn,
                    Command::OpenWordChart,
                )
                .shortcut("Ctrl+Alt+U"),
                MenuEntry::item(
                    "glass-plugin-docs",
                    t("插件开发文档"),
                    I::BookOpenText,
                    Command::OpenPluginDocs,
                )
                .shortcut("Ctrl+Alt+X"),
            ],
        }
    }

    /// 格式 submenu: headings, inline marks, lists, alignment.
    fn format_submenu(&self) -> MenuEntry {
        use eirvan_document::{InlineFormat as F, ListKind as L, TextAlign as A};
        use gpui_kit_assets::IconName as I;
        MenuEntry::Submenu {
            id: "glass-format".to_owned(),
            label: t("格式").to_owned(),
            icon: Some(I::Bold),
            children: vec![
                MenuEntry::item(
                    "glass-fmt-body",
                    t("正文"),
                    I::FileText,
                    Command::FormatHeading(0),
                )
                .shortcut("Ctrl+0"),
                MenuEntry::item(
                    "glass-fmt-h1",
                    t("一级标题"),
                    I::Heading1,
                    Command::FormatHeading(1),
                )
                .shortcut("Ctrl+1"),
                MenuEntry::item(
                    "glass-fmt-h2",
                    t("二级标题"),
                    I::Heading,
                    Command::FormatHeading(2),
                )
                .shortcut("Ctrl+2"),
                MenuEntry::item(
                    "glass-fmt-h3",
                    t("三级标题"),
                    I::Heading,
                    Command::FormatHeading(3),
                )
                .shortcut("Ctrl+3"),
                MenuEntry::Separator,
                MenuEntry::item(
                    "glass-fmt-bold",
                    t("加粗"),
                    I::Bold,
                    Command::FormatInline(F::Bold),
                )
                .shortcut("Ctrl+B"),
                MenuEntry::item(
                    "glass-fmt-italic",
                    t("斜体"),
                    I::Italic,
                    Command::FormatInline(F::Italic),
                )
                .shortcut("Ctrl+I"),
                MenuEntry::item(
                    "glass-fmt-underline",
                    t("下划线"),
                    I::Underline,
                    Command::FormatInline(F::Underline),
                )
                .shortcut("Ctrl+U"),
                MenuEntry::item(
                    "glass-fmt-strike",
                    t("删除线"),
                    I::Strikethrough,
                    Command::FormatInline(F::Strikethrough),
                ),
                MenuEntry::item(
                    "glass-fmt-highlight",
                    t("高亮"),
                    I::Highlighter,
                    Command::FormatInline(F::Highlight),
                ),
                MenuEntry::item(
                    "glass-fmt-sup",
                    t("上标"),
                    I::Superscript,
                    Command::FormatInline(F::Superscript),
                ),
                MenuEntry::item(
                    "glass-fmt-sub",
                    t("下标"),
                    I::Subscript,
                    Command::FormatInline(F::Subscript),
                ),
                MenuEntry::Separator,
                MenuEntry::item(
                    "glass-fmt-ul",
                    t("无序列表"),
                    I::List,
                    Command::FormatList(L::Unordered),
                ),
                MenuEntry::item(
                    "glass-fmt-ol",
                    t("有序列表"),
                    I::ListOrdered,
                    Command::FormatList(L::Ordered),
                ),
                MenuEntry::item(
                    "glass-fmt-task",
                    t("任务列表"),
                    I::ListChecks,
                    Command::FormatList(L::Task),
                ),
                MenuEntry::item("glass-fmt-quote", t("引用"), I::Quote, Command::FormatQuote),
                MenuEntry::Separator,
                MenuEntry::item(
                    "glass-fmt-left",
                    t("左对齐"),
                    I::TextAlignStart,
                    Command::FormatAlign(A::Left),
                ),
                MenuEntry::item(
                    "glass-fmt-center",
                    t("居中"),
                    I::TextAlignCenter,
                    Command::FormatAlign(A::Center),
                ),
                MenuEntry::item(
                    "glass-fmt-right",
                    t("右对齐"),
                    I::TextAlignEnd,
                    Command::FormatAlign(A::Right),
                ),
            ],
        }
    }

    /// 插入 submenu: link/image/table/code/Mermaid/math/footnote/TOC.
    fn insert_submenu(&self) -> MenuEntry {
        use eirvan_document::{BlockTemplate as B, InlineFormat as F};
        use gpui_kit_assets::IconName as I;
        MenuEntry::Submenu {
            id: "glass-insert".to_owned(),
            label: t("插入").to_owned(),
            icon: Some(I::Plus),
            children: vec![
                MenuEntry::item(
                    "glass-ins-link",
                    t("链接"),
                    I::Link,
                    Command::InsertTemplate(B::Link),
                )
                .shortcut("Ctrl+Shift+K"),
                MenuEntry::item(
                    "glass-ins-image",
                    t("图片"),
                    I::Image,
                    Command::InsertTemplate(B::Image),
                ),
                MenuEntry::item(
                    "glass-ins-table",
                    t("插入表格"),
                    I::Table,
                    Command::OpenTablePicker,
                ),
                MenuEntry::item(
                    "glass-ins-code",
                    t("代码块"),
                    I::Code,
                    Command::InsertTemplate(B::CodeBlock {
                        language: String::new(),
                    }),
                ),
                MenuEntry::item(
                    "glass-ins-inline-code",
                    t("行内代码"),
                    I::Code,
                    Command::FormatInline(F::InlineCode),
                )
                .shortcut("Ctrl+E"),
                MenuEntry::item(
                    "glass-ins-mermaid-flow",
                    t("流程图"),
                    I::Workflow,
                    Command::InsertTemplate(B::MermaidFlowchart),
                ),
                MenuEntry::item(
                    "glass-ins-mermaid-seq",
                    t("时序图"),
                    I::Workflow,
                    Command::InsertTemplate(B::MermaidSequence),
                ),
                MenuEntry::item(
                    "glass-ins-math-inline",
                    t("行内公式"),
                    I::Sigma,
                    Command::FormatInline(F::InlineMath),
                ),
                MenuEntry::item(
                    "glass-ins-math-block",
                    t("块级公式"),
                    I::SquareFunction,
                    Command::InsertTemplate(B::MathBlock),
                ),
                MenuEntry::item(
                    "glass-ins-footnote",
                    t("脚注"),
                    I::BookOpen,
                    Command::InsertTemplate(B::Footnote),
                ),
                MenuEntry::item("glass-ins-toc", t("目录"), I::ListTree, Command::InsertToc),
                MenuEntry::item(
                    "glass-ins-rule",
                    t("分割线"),
                    I::Minus,
                    Command::InsertTemplate(B::HorizontalRule),
                ),
            ],
        }
    }

    fn view_mode_submenu(&self, surface: EditSurface) -> MenuEntry {
        use gpui_kit_assets::IconName as I;
        let current = self.view_mode(surface);
        MenuEntry::Submenu {
            id: "glass-view-mode".to_owned(),
            label: t("显示方式").to_owned(),
            icon: Some(I::LayoutGrid),
            children: [
                (FileViewMode::List, I::LayoutList),
                (FileViewMode::SmallIcons, I::Grid2x2),
                (FileViewMode::LargeIcons, I::LayoutGrid),
            ]
            .into_iter()
            .map(|(mode, icon)| {
                MenuEntry::item(
                    match mode {
                        FileViewMode::List => "glass-view-list",
                        FileViewMode::SmallIcons => "glass-view-small",
                        FileViewMode::LargeIcons => "glass-view-large",
                    },
                    mode.label(),
                    icon,
                    Command::SetFileViewMode(surface, mode),
                )
                .checked(current == mode)
            })
            .chain([MenuEntry::Separator, MenuEntry::ScaleRow { surface }])
            .collect(),
        }
    }

    fn file_menu_entries(&self, target: &ContextTarget, _cx: &mut Context<Self>) -> Vec<MenuEntry> {
        use gpui_kit_assets::IconName as I;
        let count = self.selection.len().max(1);
        match target {
            ContextTarget::FolderBlank(dir) => vec![
                MenuEntry::item(
                    "glass-folder-new-file",
                    t("新建文件"),
                    I::FilePlus,
                    Command::NewInFolder(dir.clone(), false),
                ),
                MenuEntry::item(
                    "glass-folder-new-folder",
                    t("新建文件夹"),
                    I::FolderPlus,
                    Command::NewInFolder(dir.clone(), true),
                ),
                MenuEntry::item(
                    "glass-folder-paste",
                    t("粘贴到这里"),
                    I::ClipboardPaste,
                    Command::PasteInto(Some(dir.clone())),
                )
                .shortcut("Ctrl+V"),
                MenuEntry::Separator,
                MenuEntry::item(
                    "glass-folder-refresh",
                    t("刷新"),
                    I::RefreshCw,
                    Command::RefreshTree,
                ),
                MenuEntry::item(
                    "glass-folder-close-vault",
                    t("关闭仓库"),
                    I::FolderX,
                    Command::CloseVault,
                ),
                MenuEntry::Separator,
                self.view_mode_submenu(EditSurface::Folder),
            ],
            ContextTarget::Entry(path, _) => {
                let is_dir = self.is_known_dir(path);
                let meta = self.meta_for(path);
                let mut entries = vec![
                    MenuEntry::item(
                        "glass-entry-open",
                        if count > 1 {
                            tf("打开（{count} 项）", &[("count", count.to_string())])
                        } else {
                            t("打开").to_owned()
                        },
                        I::FolderOpen,
                        Command::OpenSelected,
                    ),
                    MenuEntry::Separator,
                    MenuEntry::item(
                        "glass-entry-copy",
                        tf("复制（{count} 项）", &[("count", count.to_string())]),
                        I::Copy,
                        Command::CopySelection,
                    )
                    .shortcut("Ctrl+C"),
                    MenuEntry::item(
                        "glass-entry-paste",
                        t("粘贴到这里"),
                        I::ClipboardPaste,
                        Command::PasteInto(Some(path.clone())),
                    )
                    .shortcut("Ctrl+V"),
                    MenuEntry::item(
                        "glass-entry-cut",
                        tf("剪切（{count} 项）", &[("count", count.to_string())]),
                        I::Scissors,
                        Command::CutSelection,
                    )
                    .shortcut("Ctrl+X"),
                    MenuEntry::item(
                        "glass-entry-move",
                        t("移动到…"),
                        I::FolderInput,
                        Command::MoveSelection,
                    ),
                    MenuEntry::item(
                        "glass-entry-rename",
                        t("重命名"),
                        I::Pencil,
                        Command::RenameSelection,
                    )
                    .shortcut("F2"),
                    MenuEntry::item(
                        "glass-entry-delete",
                        tf("删除（{count} 项）", &[("count", count.to_string())]),
                        I::Trash,
                        Command::DeleteSelection,
                    )
                    .shortcut("Delete")
                    .danger(),
                    MenuEntry::Separator,
                    MenuEntry::ColorRow {
                        is_tag: true,
                        current: meta.tag.clone(),
                    },
                ];
                if is_dir {
                    entries.push(MenuEntry::ColorRow {
                        is_tag: false,
                        current: meta.folder_color.clone(),
                    });
                    entries.push(
                        MenuEntry::item(
                            "glass-entry-pin",
                            if meta.pinned {
                                t("取消置顶")
                            } else {
                                t("置顶文件夹")
                            },
                            I::Pin,
                            Command::TogglePin,
                        )
                        .checked(meta.pinned),
                    );
                    entries.push(
                        MenuEntry::item(
                            "glass-entry-favorite",
                            if meta.favorite {
                                t("取消收藏")
                            } else {
                                t("收藏文件夹")
                            },
                            I::Star,
                            Command::ToggleFavorite,
                        )
                        .checked(meta.favorite),
                    );
                }
                if is_dir && count == 1 {
                    if eirvan_vault_crypto::is_encrypted(path) {
                        if self.shared.unlocked.borrow().contains_key(path) {
                            entries.push(MenuEntry::Separator);
                            entries.push(MenuEntry::item(
                                "glass-entry-lock",
                                t("锁定文件夹"),
                                I::FolderClosed,
                                Command::LockFolder(path.clone()),
                            ));
                            entries.push(MenuEntry::item(
                                "glass-entry-change-pw",
                                t("修改加密口令…"),
                                I::Settings,
                                Command::ChangeFolderPassword(path.clone()),
                            ));
                            entries.push(MenuEntry::item(
                                "glass-entry-decrypt",
                                t("解除加密…"),
                                I::FolderOpen,
                                Command::DecryptFolder(path.clone()),
                            ));
                        } else {
                            entries.push(MenuEntry::Separator);
                            entries.push(MenuEntry::item(
                                "glass-entry-unlock",
                                t("解锁文件夹…"),
                                I::FolderOpen,
                                Command::UnlockFolder(path.clone()),
                            ));
                        }
                    } else if self.encrypted_root_of(path).is_none() {
                        entries.push(MenuEntry::Separator);
                        entries.push(MenuEntry::item(
                            "glass-entry-encrypt",
                            t("加密上锁…"),
                            I::FolderClosed,
                            Command::EncryptFolder(path.clone()),
                        ));
                    }
                }
                entries.push(MenuEntry::Separator);
                entries.push(MenuEntry::item(
                    "glass-entry-merge",
                    t("合并文档…"),
                    I::Combine,
                    Command::MergeSelection,
                ));
                entries.push(MenuEntry::item(
                    "glass-entry-batch",
                    t("批量操作…"),
                    I::Layers,
                    Command::OpenBatchOps,
                ));
                entries.push(MenuEntry::item(
                    "glass-entry-properties",
                    t("属性"),
                    I::Info,
                    Command::ShowProperties,
                ));
                entries
            }
        }
    }

    /// Run a selected menu item's command. The menu closes
    /// first, unconditionally — this is the single place every
    /// glass menu (mouse click and keyboard Enter, top level and
    /// submenu) goes through, so no command handler has to
    /// remember to dismiss the menu. (Handlers that also clear
    /// `context_menu` are harmless no-ops now.) Focus returns to
    /// wherever it was before the menu opened, then the command
    /// runs and may move focus itself (rename input, annotation
    /// dialog, text target, …). Closing first also covers
    /// commands whose dispatch returns early — already-active
    /// tab, remotely disabled feature — which previously left
    /// the menu hanging open.
    fn run_glass_menu_command(
        &mut self,
        command: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(prev) = self.context_menu.take().and_then(|menu| menu.prev_focus) {
            prev.focus(window, cx);
        }
        self.dispatch(command, window, cx);
        cx.notify();
    }

    /// One left-aligned menu row: icon slot + label at the left,
    /// shortcut / chevron at the right. Never centred. Fixed
    /// 24px height, 12px label (macOS-menu proportions).
    fn glass_menu_row(
        &self,
        entry: &MenuEntry,
        index: usize,
        in_submenu: bool,
        highlighted: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        match entry {
            MenuEntry::Separator => div()
                .id((
                    if in_submenu {
                        "glass-sub-separator"
                    } else {
                        "glass-separator"
                    },
                    index,
                ))
                .h(px(MENU_SEPARATOR_H))
                .flex()
                .items_center()
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if *hovered && let Some(menu) = &mut this.context_menu {
                        if in_submenu {
                            menu.sub_hover = None;
                        } else {
                            menu.hover = None;
                            menu.open_submenu = None;
                            menu.sub_hover = None;
                        }
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .mx(px(10.))
                        .flex_1()
                        .h(px(1.))
                        .bg(cx.theme().foreground.opacity(0.10)),
                )
                .into_any_element(),
            // Colour rows keep the menu open on purpose: a dot
            // can be re-picked, and the custom dot swaps the menu
            // for the colour picker (which dismisses it).
            MenuEntry::ColorRow { is_tag, current } => div()
                .id((
                    if *is_tag {
                        "glass-tag-row"
                    } else {
                        "glass-folder-color-row"
                    },
                    index,
                ))
                .w_full()
                .h(px(MENU_ROW_H))
                .flex()
                .items_center()
                .overflow_hidden()
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if *hovered && let Some(menu) = &mut this.context_menu {
                        menu.hover = None;
                        menu.open_submenu = None;
                        menu.sub_hover = None;
                        cx.notify();
                    }
                }))
                .child(self.color_row(
                    if *is_tag {
                        t("标记颜色")
                    } else {
                        t("文件夹颜色")
                    },
                    *is_tag,
                    current.as_deref(),
                    cx,
                ))
                .into_any_element(),
            // Entry-size slider: keeps the menu (and submenu)
            // open while dragging, like the colour rows. The
            // slider itself dispatches through the unified
            // command layer, which checks `file_view_mode`.
            MenuEntry::ScaleRow { surface } => {
                let surface = *surface;
                v_flex()
                    .id(("glass-scale-row", index))
                    .w_full()
                    .h(px(46.))
                    .flex_none()
                    .justify_center()
                    .gap_0p5()
                    .px(px(10.))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered && let Some(menu) = &mut this.context_menu {
                            menu.sub_hover = None;
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(cx.theme().popover_foreground)
                            .child(t("显示大小")),
                    )
                    .child(self.view_scale_slider(surface, "menu-folder-view-scale", 64., cx))
                    .into_any_element()
            }
            MenuEntry::Item {
                id,
                label,
                icon,
                shortcut,
                checked,
                disabled,
                danger,
                command,
            } => {
                let command = command.clone();
                let disabled = *disabled;
                let danger = *danger;
                let lit = highlighted && !disabled;
                h_flex()
                    .id(SharedString::from(id.clone()))
                    .w_full()
                    .h(px(MENU_ROW_H))
                    .flex_none()
                    .items_center()
                    .justify_start()
                    .gap_1p5()
                    .px(px(10.))
                    .rounded(px(design::radius::CONTROL))
                    .text_size(px(13.))
                    .line_height(px(16.))
                    .text_left()
                    .text_color(cx.theme().popover_foreground)
                    // macOS-style highlight: solid accent fill,
                    // label flips to the on-accent colour (red
                    // fill for destructive items).
                    .when(lit && !danger, |this| {
                        this.bg(cx.theme().primary)
                            .text_color(cx.theme().primary_foreground)
                    })
                    .when(lit && danger, |this| {
                        this.bg(cx.theme().danger)
                            .text_color(cx.theme().danger_foreground)
                    })
                    .when(disabled, |this| this.opacity(0.4))
                    .when(danger && !lit && !disabled, |this| {
                        this.text_color(cx.theme().danger)
                    })
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered && let Some(menu) = &mut this.context_menu {
                            if in_submenu {
                                menu.sub_hover = Some(index);
                            } else {
                                menu.hover = Some(index);
                                menu.open_submenu = None;
                                menu.sub_hover = None;
                            }
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if !disabled {
                            this.run_glass_menu_command(command.clone(), window, cx);
                        }
                    }))
                    .child(
                        div()
                            .w(px(16.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .children(if id == "glass-word-chart" {
                                // 字数统计图表： GitHub heatmap
                                // squares, same mark as the ribbon.
                                Some(super::dialog_chrome::heatmap_icon(cx, 3.5))
                            } else {
                                icon.map(|icon| {
                                    Icon::new(icon).with_size(px(14.)).into_any_element()
                                })
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_left()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .child(label.clone()),
                    )
                    .children(
                        checked.then(|| {
                            Icon::new(gpui_kit_assets::IconName::Check).with_size(px(12.))
                        }),
                    )
                    .children(shortcut.map(|shortcut| {
                        div()
                            .flex_none()
                            .text_size(px(12.))
                            .text_color(if lit {
                                if danger {
                                    cx.theme().danger_foreground.opacity(0.8)
                                } else {
                                    cx.theme().primary_foreground.opacity(0.8)
                                }
                            } else {
                                cx.theme().muted_foreground
                            })
                            .child(shortcut)
                    }))
                    .into_any_element()
            }
            MenuEntry::Submenu {
                id, label, icon, ..
            } => h_flex()
                .id(SharedString::from(id.clone()))
                .w_full()
                .h(px(MENU_ROW_H))
                .flex_none()
                .items_center()
                .justify_start()
                .gap_1p5()
                .px(px(10.))
                .rounded(px(design::radius::CONTROL))
                .text_size(px(13.))
                .line_height(px(16.))
                .text_left()
                .text_color(cx.theme().popover_foreground)
                .when(highlighted, |this| {
                    this.bg(cx.theme().primary)
                        .text_color(cx.theme().primary_foreground)
                })
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if *hovered && let Some(menu) = &mut this.context_menu {
                        menu.hover = Some(index);
                        menu.open_submenu = Some(index);
                        menu.sub_hover = None;
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(menu) = &mut this.context_menu {
                        menu.hover = Some(index);
                        menu.open_submenu = if menu.open_submenu == Some(index) {
                            None
                        } else {
                            Some(index)
                        };
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .w(px(16.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .children(icon.map(|icon| Icon::new(icon).with_size(px(14.)))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_left()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(label.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(if highlighted {
                            cx.theme().primary_foreground.opacity(0.8)
                        } else {
                            cx.theme().muted_foreground
                        })
                        .child(
                            Icon::new(gpui_kit_assets::IconName::ChevronRight).with_size(px(12.)),
                        ),
                )
                .into_any_element(),
        }
    }

    /// Menu surface shared by the menu and its submenu, in the
    /// macOS menu style: one flat opaque popover colour with
    /// the pre-blurred frosted texture hazed over it — no
    /// gradient, never see-through (text behind a context menu
    /// must not show through), 10px radius, hairline edge,
    /// soft shadow.
    /// `height` is exact (see `menu_panel_height`, already capped
    /// to the window); the row list fills it and scrolls when the
    /// entries are taller than the cap.
    #[allow(clippy::too_many_arguments)]
    fn glass_menu_panel(
        &self,
        id: &'static str,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        entries: &[MenuEntry],
        in_submenu: bool,
        highlight: Option<usize>,
        scroll: &gpui::ScrollHandle,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = cx.theme().clone();
        let rows: Vec<gpui::AnyElement> = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                self.glass_menu_row(entry, index, in_submenu, highlight == Some(index), cx)
            })
            .collect();
        let panel = div()
            .id(id)
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(width))
            .h(px(height))
            .rounded(px(design::radius::PANEL))
            .border_1()
            .border_color(theme.border.opacity(design::hairline::SHELL))
            .bg(theme.popover)
            .shadow_md()
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            // The wheel scrolls the menu, never the surface
            // behind it (the row list's own scroll handler runs
            // first as the event bubbles up to the panel).
            .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            // Frosted haze only: the pre-blurred texture over
            // the flat opaque base. (The old opaque gradient
            // overlay hid this layer entirely.)
            .child(fan_glass::frosted_layer_radius(
                theme.primary.opacity(0.18),
                theme.popover,
                0.35,
                design::radius::PANEL,
            ))
            .child(
                div()
                    .absolute()
                    .left(px(10.))
                    .right(px(10.))
                    .top_0()
                    .h(px(1.))
                    .bg(theme.foreground.opacity(0.12)),
            )
            .child(
                v_flex()
                    .relative()
                    .id(if in_submenu {
                        "glass-submenu-rows"
                    } else {
                        "glass-menu-rows"
                    })
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(scroll)
                    .p(px(MENU_PANEL_PAD))
                    .children(rows),
            );
        // 160ms anchored entrance (design::duration::MENU);
        // submenu swaps keep the same id, so they do not replay.
        self.menu_motion(format!("{id}-motion"), panel, cx)
            .into_any_element()
    }

    /// The unified glass context-menu overlay. Clicking anywhere
    /// else (either button) closes it; Esc and arrow keys work via
    /// the overlay's focus handle.
    pub fn glass_menu_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let menu = self.context_menu.as_ref()?;
        let entries = self.glass_menu_entries(&menu.kind, cx);
        // Exact height, capped to the window: a taller menu
        // scrolls inside its panel instead of running off-screen.
        let max_height = (self.viewport_h - MENU_MARGIN * 2.).max(MENU_ROW_H * 2.);
        let menu_height = menu_panel_height(&entries).min(max_height);
        let menu_width = menu_panel_width(&entries);
        let (menu_x, menu_y) = flip_menu_position(
            menu.x,
            menu.y,
            menu_width,
            menu_height,
            self.viewport_w,
            self.viewport_h,
        );
        let mut panels = vec![self.glass_menu_panel(
            "glass-context-menu",
            menu_x,
            menu_y,
            menu_width,
            menu_height,
            &entries,
            false,
            menu.hover,
            &menu.scroll,
            cx,
        )];
        if let Some(open) = menu.open_submenu
            && let Some(MenuEntry::Submenu { children, .. }) = entries.get(open)
        {
            // Submenu opens to the right, flipping left near the edge.
            let sub_width = menu_panel_width(children);
            let sub_x = if menu_x + menu_width + sub_width + 12. <= self.viewport_w {
                menu_x + menu_width + 4.
            } else {
                (menu_x - sub_width - 4.).max(MENU_MARGIN)
            };
            // Align with the parent row's actual position: exact
            // heights of the rows above it, shifted by how far
            // the parent panel is scrolled. The submenu's first
            // row then lines up with the parent row.
            let row_offset: f32 = entries[..open].iter().map(menu_entry_height).sum();
            let sub_height = menu_panel_height(children).min(max_height);
            let sub_y = menu_y + 1. + row_offset + menu.scroll.offset().y.as_f32();
            let (_, sub_y) = clamp_menu_position(
                sub_x,
                sub_y,
                sub_width,
                sub_height,
                self.viewport_w,
                self.viewport_h,
            );
            panels.push(self.glass_menu_panel(
                "glass-context-submenu",
                sub_x,
                sub_y,
                sub_width,
                sub_height,
                children,
                true,
                menu.sub_hover,
                &menu.sub_scroll,
                cx,
            ));
        }
        let key_entries = entries.clone();
        Some(
            div()
                .absolute()
                .inset_0()
                .track_focus(&self.menu_focus)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.dispatch(Command::CloseContextMenu, window, cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, window, cx| {
                        this.dispatch(Command::CloseContextMenu, window, cx);
                    }),
                )
                // Wheeling outside the panels must not scroll the
                // document behind the open menu.
                .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
                .on_key_down(
                    cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                        this.glass_menu_key(&key_entries, event, window, cx);
                    }),
                )
                .children(panels)
                .into_any_element(),
        )
    }

    fn glass_menu_key(
        &mut self,
        entries: &[MenuEntry],
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let Some(menu) = &mut self.context_menu else {
            return;
        };
        match key {
            "escape" => self.dispatch(Command::CloseContextMenu, window, cx),
            "down" | "up" => {
                let delta = if key == "down" { 1 } else { -1 };
                if let Some(open) = menu.open_submenu
                    && menu.sub_hover.is_some()
                    && let Some(MenuEntry::Submenu { children, .. }) = entries.get(open)
                {
                    menu.sub_hover = next_actionable(children, menu.sub_hover, delta);
                    if let Some(sub) = menu.sub_hover {
                        menu.sub_scroll.scroll_to_item(sub);
                    }
                } else {
                    menu.hover = next_actionable(entries, menu.hover, delta);
                    menu.open_submenu = match menu.hover.and_then(|i| entries.get(i)) {
                        Some(MenuEntry::Submenu { .. }) => menu.hover,
                        _ => None,
                    };
                    menu.sub_hover = None;
                    // Keep the keyboard cursor visible when the
                    // menu is taller than the window.
                    if let Some(hover) = menu.hover {
                        menu.scroll.scroll_to_item(hover);
                    }
                }
                cx.notify();
            }
            "right" => {
                if let Some(hover) = menu.hover
                    && let Some(MenuEntry::Submenu { children, .. }) = entries.get(hover)
                {
                    menu.open_submenu = Some(hover);
                    menu.sub_hover = next_actionable(children, None, 1);
                    cx.notify();
                }
            }
            "left" => {
                menu.open_submenu = None;
                menu.sub_hover = None;
                cx.notify();
            }
            "enter" => {
                let command = if let (Some(open), Some(sub)) = (menu.open_submenu, menu.sub_hover) {
                    match entries.get(open) {
                        Some(MenuEntry::Submenu { children, .. }) => match children.get(sub) {
                            Some(MenuEntry::Item {
                                command,
                                disabled: false,
                                ..
                            }) => Some(command.clone()),
                            _ => None,
                        },
                        _ => None,
                    }
                } else {
                    match menu.hover.and_then(|i| entries.get(i)) {
                        Some(MenuEntry::Item {
                            command,
                            disabled: false,
                            ..
                        }) => Some(command.clone()),
                        Some(MenuEntry::Submenu { .. }) => {
                            menu.open_submenu = menu.hover;
                            cx.notify();
                            None
                        }
                        _ => None,
                    }
                };
                if let Some(command) = command {
                    // Same close-then-run path as a mouse click.
                    self.run_glass_menu_command(command, window, cx);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(disabled: bool) -> MenuEntry {
        MenuEntry::item(
            "x",
            "x",
            gpui_kit_assets::IconName::Copy,
            Command::CloseContextMenu,
        )
        .disabled(disabled)
    }

    #[test]
    fn menu_position_clamps_inside_viewport() {
        assert_eq!(
            clamp_menu_position(100., 100., 252., 300., 1280., 800.),
            (100., 100.)
        );
        // Low/right opens flip back inside instead of running off.
        assert_eq!(
            clamp_menu_position(1200., 700., 252., 300., 1280., 800.),
            (1020., 492.)
        );
        assert_eq!(
            clamp_menu_position(-5., -5., 252., 300., 1280., 800.),
            (8., 8.)
        );
    }

    #[test]
    fn menu_flips_up_and_left_at_window_edges() {
        // Fits below/right of the click: opens from the click.
        assert_eq!(
            flip_menu_position(100., 100., 272., 300., 1280., 800.),
            (100., 100.)
        );
        // Bottom right-click: opens upward, bottom edge at the
        // click, instead of running off the bottom.
        assert_eq!(
            flip_menu_position(100., 750., 272., 300., 1280., 800.),
            (100., 450.)
        );
        // Right-edge click: opens leftward from the click.
        assert_eq!(
            flip_menu_position(1200., 100., 272., 300., 1280., 800.),
            (928., 100.)
        );
        // Neither side fits vertically: slide-clamps inside.
        assert_eq!(
            flip_menu_position(100., 300., 272., 500., 1280., 800.),
            (100., 292.)
        );
        // Window-sized menu: pinned to the margin, scrolls inside.
        assert_eq!(
            flip_menu_position(640., 400., 272., 784., 1280., 800.),
            (640., 8.)
        );
    }

    #[test]
    fn menu_panel_height_is_exact_row_sum() {
        let entries = vec![
            entry(false),
            MenuEntry::Separator,
            entry(false),
            MenuEntry::ColorRow {
                is_tag: true,
                current: None,
            },
        ];
        // 28 + 9 + 28 + 28 rows, 6px padding ×2, 1px border ×2.
        assert_eq!(menu_panel_height(&entries), 107.);
        assert_eq!(menu_panel_height(&[]), 14.);
    }

    #[test]
    fn menu_width_fits_text() {
        // 更多标题： three short labels -> narrow panel, not 272.
        let entries = vec![
            MenuEntry::item(
                "a",
                "四级标题",
                gpui_kit_assets::IconName::Heading,
                Command::FormatHeading(4),
            ),
            MenuEntry::item(
                "b",
                "五级标题",
                gpui_kit_assets::IconName::Heading,
                Command::FormatHeading(5),
            ),
        ];
        assert!(menu_panel_width(&entries) < 170.);
        // Long label + shortcut widens, clamped at 300.
        let entries = vec![
            MenuEntry::item(
                "a",
                "这是一个很长很长的菜单项名称啊",
                gpui_kit_assets::IconName::Heading,
                Command::FormatHeading(4),
            )
            .shortcut("Ctrl+Shift+Alt+H"),
        ];
        assert!(menu_panel_width(&entries) > 240.);
    }

    #[test]
    fn keyboard_cursor_skips_separators_and_disabled() {
        let entries = vec![
            entry(false),
            MenuEntry::Separator,
            entry(true),
            entry(true),
            entry(false),
        ];
        assert_eq!(next_actionable(&entries, None, 1), Some(0));
        assert_eq!(next_actionable(&entries, Some(0), 1), Some(4));
        assert_eq!(next_actionable(&entries, Some(4), 1), Some(0));
        assert_eq!(next_actionable(&entries, Some(0), -1), Some(4));
        assert_eq!(next_actionable(&[MenuEntry::Separator], None, 1), None);
    }
}
