//! Workspace-plus tools: dark-mode schedule （深色定时）, font
//! manager （字体）, print layout preview （打印排版预览）,
//! keybinding customization （快捷键自定义）, workspace snapshots
//! （工作区快照） and the notification centre （通知中心）. Pure
//! logic lives in `eirvan_settings::workspace_plus` and
//! `eirvan_document::print`; every entry point funnels through
//! `Command` dispatch so the registry switches (`dark_schedule`
//! / `font_manager` / `print_preview` / `keybindings` /
//! `workspace_snapshots` / `notification_center`) gate menu,
//! ribbon, right-click, shortcuts, settings and tool search
//! alike. Closing the panel is exempt in dispatch so a remote
//! switch can never trap the user; remotely disabling
//! `keybindings` / `font_manager` / `dark_schedule` also
//! re-applies defaults through the switches observer.
//!
//! Boundaries stated in the guide: the print preview is a
//! layout estimate (page breaks), printing itself goes through
//! the exported PDF; deleting an imported font removes the file
//! but the family stays registered until restart (GPUI cannot
//! unregister); snapshot restore never closes tabs, so unsaved
//! work is never dropped; notifications are session memory.

use super::*;
use eirvan_document::print::{FONT_SIZES_PT, MARGIN_PRESETS_MM, Paper, PrintLayout, paginate};
use eirvan_settings::workspace_plus::{
    WorkspaceSnapshot, dark_active, effective_keystroke, font_data_extension, font_file_extension,
    imported_font_path, keystroke_conflict, keystroke_label, load_snapshots, looks_like_error,
    new_font_families, normalize_keystroke, save_snapshots, scheduled_theme_id,
    set_keybinding_override,
};

/// Print pagination cache: (tab id, session revision, layout
/// key) -> pages. Recomputed only when one of those changes.
pub(super) type PrintCache = RefCell<
    Option<(
        (u64, u64, String),
        Vec<Vec<eirvan_document::print::PrintLine>>,
    )>,
>;

/// Which workspace-plus panel is open (one at a time).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PlusPanel {
    Fonts,
    Print,
    Keys,
    Snapshots,
    Notifications,
}

/// Customizable actions: (id = GPUI action struct name, label,
/// built-in default keystroke). Defaults must match `bind_keys`;
/// overrides rebind at runtime with targeted `Unbind` + rebind.
pub(super) const KEYBIND_CATALOG: &[(&str, &str, &str)] = &[
    ("New", "新建文件", "ctrl-n"),
    ("Open", "打开文件", "ctrl-o"),
    ("Save", "保存", "ctrl-s"),
    ("SaveAs", "另存为", "ctrl-shift-s"),
    ("SaveVersion", "记录版本", "ctrl-alt-s"),
    ("InsertFile", "插入文件", "ctrl-shift-i"),
    ("ToggleHistory", "时光机", "ctrl-h"),
    ("ToggleLeftWorkspace", "左侧工作区", "ctrl-alt-l"),
    ("ToggleRightWorkspace", "右侧工作区", "ctrl-shift-b"),
    ("CloseTab", "关闭标签页", "ctrl-w"),
    ("ToolSearch", "工具搜索", "ctrl-k"),
    ("FileSearch", "文件搜索", "ctrl-shift-f"),
    ("NextTab", "下一个标签页", "ctrl-tab"),
    ("PrevTab", "上一个标签页", "ctrl-shift-tab"),
    ("DetachTab", "独立窗口", "ctrl-shift-d"),
    ("FmtBold", "加粗", "ctrl-b"),
    ("FmtItalic", "斜体", "ctrl-i"),
    ("FmtUnderline", "下划线", "ctrl-u"),
    ("FmtLink", "链接", "ctrl-shift-k"),
    ("OpenTypography", "字号 / 行距", "ctrl-alt-shift-z"),
    ("ToggleReadingMode", "阅读模式", "ctrl-alt-shift-e"),
    ("OpenPomodoro", "番茄钟", "ctrl-alt-shift-t"),
    ("QuickCapture", "快速速记", "ctrl-alt-n"),
    ("ExportPdf", "导出 PDF", "ctrl-shift-p"),
    ("ToggleDarkSchedule", "深色定时", "ctrl-alt-shift-u"),
    ("OpenFontManager", "字体", "ctrl-alt-shift-j"),
    ("OpenPrintPreview", "打印排版预览", "ctrl-p"),
    ("OpenKeybindings", "快捷键自定义", "ctrl-alt-shift-y"),
    ("OpenSnapshots", "工作区快照", "ctrl-alt-shift-o"),
    ("OpenNotifications", "通知中心", "ctrl-alt-shift-q"),
    ("OpenVanPassword", "给 .van 设置密码", "ctrl-alt-v"),
    ("OpenWatermarkExport", "水印导出", "ctrl-alt-shift-w"),
    ("OpenWordChart", "字数统计图表", "ctrl-alt-u"),
    ("OpenPluginDocs", "插件开发文档", "ctrl-alt-x"),
    ("OpenFindReplace", "查找和替换", "ctrl-shift-r"),
];

/// Builds the GPUI action for one catalog id.
fn keybind_action(id: &str) -> Option<Box<dyn gpui::Action>> {
    Some(match id {
        "New" => Box::new(New),
        "Open" => Box::new(Open),
        "Save" => Box::new(Save),
        "SaveAs" => Box::new(SaveAs),
        "SaveVersion" => Box::new(SaveVersion),
        "InsertFile" => Box::new(InsertFile),
        "ToggleHistory" => Box::new(ToggleHistory),
        "ToggleLeftWorkspace" => Box::new(ToggleLeftWorkspace),
        "ToggleRightWorkspace" => Box::new(ToggleRightWorkspace),
        "CloseTab" => Box::new(CloseTab),
        "ToolSearch" => Box::new(ToolSearch),
        "FileSearch" => Box::new(FileSearch),
        "NextTab" => Box::new(NextTab),
        "PrevTab" => Box::new(PrevTab),
        "DetachTab" => Box::new(DetachTab),
        "FmtBold" => Box::new(FmtBold),
        "FmtItalic" => Box::new(FmtItalic),
        "FmtUnderline" => Box::new(FmtUnderline),
        "FmtLink" => Box::new(FmtLink),
        "OpenTypography" => Box::new(OpenTypography),
        "ToggleReadingMode" => Box::new(ToggleReadingMode),
        "OpenPomodoro" => Box::new(OpenPomodoro),
        "QuickCapture" => Box::new(QuickCapture),
        "ExportPdf" => Box::new(ExportPdf),
        "ToggleDarkSchedule" => Box::new(ToggleDarkSchedule),
        "OpenFontManager" => Box::new(OpenFontManager),
        "OpenPrintPreview" => Box::new(OpenPrintPreview),
        "OpenKeybindings" => Box::new(OpenKeybindings),
        "OpenSnapshots" => Box::new(OpenSnapshots),
        "OpenNotifications" => Box::new(OpenNotifications),
        "OpenVanPassword" => Box::new(OpenVanPassword),
        "OpenWatermarkExport" => Box::new(OpenWatermarkExport),
        "OpenWordChart" => Box::new(OpenWordChart),
        "OpenPluginDocs" => Box::new(OpenPluginDocs),
        "OpenFindReplace" => Box::new(OpenFindReplace),
        _ => return None,
    })
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl SharedState {
    /// Theme id the dark schedule wants now, when the schedule
    /// is enabled in settings and not remotely switched off.
    pub(super) fn scheduled_theme(&self, cx: &App) -> Option<String> {
        if !self.online.read(cx).feature("dark_schedule") {
            return None;
        }
        let settings = self.settings();
        scheduled_theme_id(
            settings.dark_schedule_enabled,
            assist::local_hour(),
            settings.dark_start,
            settings.dark_end,
            &settings.light_theme_id,
            &settings.dark_theme_id,
        )
    }

    /// Applies the font-manager families over the theme fonts.
    /// Empty family (or the feature remotely off) restores the
    /// defaults captured at startup.
    pub(super) fn apply_fonts(&self, cx: &mut App) {
        let settings = self.settings();
        let on = self.online.read(cx).feature("font_manager");
        let ui = if on && !settings.ui_font_family.is_empty() {
            settings.ui_font_family.clone()
        } else {
            self.default_ui_font.clone()
        };
        let mono = if on && !settings.editor_font_family.is_empty() {
            settings.editor_font_family.clone()
        } else {
            self.default_mono_font.clone()
        };
        gpui_component::Theme::update(cx, |theme| {
            theme.font_family = ui.into();
            theme.mono_font_family = mono.into();
        });
        self.notify_all(cx);
    }

    /// Registers every imported font file with the text system.
    /// Called once at startup and after a user-data import;
    /// missing or corrupt files are skipped, never fatal.
    pub(super) fn load_imported_fonts(&self, cx: &mut App) {
        for (file, _family) in &self.settings().imported_fonts {
            if let Ok(bytes) = std::fs::read(imported_font_path(file)) {
                let _ = cx
                    .text_system()
                    .add_fonts(vec![std::borrow::Cow::Owned(bytes)]);
            }
        }
    }

    /// Brings the live keymap in line with the overrides (or the
    /// defaults, when `keybindings` is remotely off): each
    /// changed action gets a targeted `Unbind` for its previous
    /// keystroke and a fresh binding for the new one. GPUI only
    /// lets an `Unbind` suppress earlier bindings, so re-binding
    /// afterwards works and changes apply immediately.
    pub(crate) fn apply_keybindings(&self, cx: &mut App) {
        let settings = self.settings();
        let on = self.online.read(cx).feature("keybindings");
        let mut applied = self.applied_keys.borrow_mut();
        let mut bindings: Vec<KeyBinding> = Vec::new();
        for (id, _label, default) in KEYBIND_CATALOG {
            let desired = if on {
                effective_keystroke(&settings.keybinding_overrides, id, default)
            } else {
                default
            }
            .to_owned();
            let current = applied.get(*id).cloned().unwrap_or_default();
            if current == desired {
                continue;
            }
            if !current.is_empty()
                && let Ok(binding) = KeyBinding::load(
                    &current,
                    Box::new(gpui::Unbind(format!("eirvan::{id}").into())),
                    gpui::KeyBindingContextPredicate::parse(CONTEXT)
                        .ok()
                        .map(std::rc::Rc::new),
                    false,
                    None,
                    cx,
                )
            {
                bindings.push(binding);
            }
            if !desired.is_empty()
                && let Some(action) = keybind_action(id)
                && let Ok(binding) = KeyBinding::load(
                    &desired,
                    action,
                    gpui::KeyBindingContextPredicate::parse(CONTEXT)
                        .ok()
                        .map(std::rc::Rc::new),
                    false,
                    None,
                    cx,
                )
            {
                bindings.push(binding);
            }
            applied.insert((*id).to_owned(), desired);
        }
        drop(applied);
        if !bindings.is_empty() {
            cx.bind_keys(bindings);
        }
    }

    /// Records one status report into the notification centre
    /// when enabled (and, in errors-only mode, only failures).
    pub(super) fn record_notification(&self, text: &str, cx: &App) {
        if !self.online.read(cx).feature("notification_center") {
            return;
        }
        let settings = self.settings();
        if !settings.notifications_enabled {
            return;
        }
        if settings.notifications_errors_only && !looks_like_error(text) {
            return;
        }
        self.notifications.borrow_mut().push(text, now_secs());
    }

    pub(super) fn unread_notifications(&self) -> usize {
        self.notifications.borrow().unread()
    }
}

impl EditorView {
    /// 3-second poll tick: flip the theme when the dark schedule
    /// crosses its boundary.
    pub(super) fn plus_tick(&mut self, cx: &mut Context<Self>) {
        if let Some(wanted) = self.shared.scheduled_theme(cx)
            && self.shared.current_theme().id != wanted
        {
            self.shared.apply_selected_theme(cx);
            self.report(
                if dark_active(
                    assist::local_hour(),
                    self.shared.settings().dark_start,
                    self.shared.settings().dark_end,
                ) {
                    t("深色定时：已切换到深色主题")
                } else {
                    t("深色定时：已切换到浅色主题")
                },
                cx,
            );
        }
    }

    pub(super) fn open_plus_panel(&mut self, panel: PlusPanel, cx: &mut Context<Self>) {
        self.plus_panel = Some(panel);
        match panel {
            PlusPanel::Fonts => {
                if self.font_names_cache.is_empty() {
                    self.font_names_cache = cx.text_system().all_font_names();
                }
            }
            PlusPanel::Snapshots => {
                self.snapshots_cache = load_snapshots().snapshots;
            }
            PlusPanel::Notifications => {
                self.shared.notifications.borrow_mut().mark_all_read();
            }
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn close_plus_panel(&mut self, cx: &mut Context<Self>) {
        self.plus_panel = None;
        self.keys_recording = None;
        self.keys_interceptor = None;
        cx.notify();
    }

    // ---- 深色定时 ----

    pub(super) fn toggle_dark_schedule(&mut self, cx: &mut Context<Self>) {
        let on = !self.shared.settings().dark_schedule_enabled;
        self.shared
            .update_settings(|settings| settings.dark_schedule_enabled = on);
        self.shared.apply_selected_theme(cx);
        self.report(
            if on {
                t("深色定时已开启：到点自动切换深色/浅色主题")
            } else {
                t("深色定时已关闭：主题回到手动选择")
            },
            cx,
        );
        cx.notify();
    }

    pub(super) fn dark_schedule_hours(
        &mut self,
        start_delta: i32,
        end_delta: i32,
        cx: &mut Context<Self>,
    ) {
        self.shared.update_settings(|settings| {
            settings.dark_start =
                (i32::from(settings.dark_start) + start_delta).rem_euclid(24) as u8;
            settings.dark_end = (i32::from(settings.dark_end) + end_delta).rem_euclid(24) as u8;
        });
        self.shared.apply_selected_theme(cx);
        cx.notify();
    }

    /// Cycles the light (or dark) slot through built-in themes
    /// of that mode.
    pub(super) fn cycle_schedule_theme(&mut self, dark: bool, cx: &mut Context<Self>) {
        let settings = self.shared.settings();
        let current = if dark {
            settings.dark_theme_id.clone()
        } else {
            settings.light_theme_id.clone()
        };
        let candidates: Vec<String> = eirvan_theme::builtins()
            .into_iter()
            .filter(|theme| theme.mode.is_dark() == dark)
            .map(|theme| theme.id)
            .collect();
        if candidates.is_empty() {
            return;
        }
        let index = candidates
            .iter()
            .position(|id| *id == current)
            .map(|index| (index + 1) % candidates.len())
            .unwrap_or(0);
        let next = candidates[index].clone();
        self.shared.update_settings(|settings| {
            if dark {
                settings.dark_theme_id = next;
            } else {
                settings.light_theme_id = next;
            }
        });
        self.shared.apply_selected_theme(cx);
        cx.notify();
    }

    fn schedule_theme_name(&self, dark: bool) -> String {
        let settings = self.shared.settings();
        let id = if dark {
            &settings.dark_theme_id
        } else {
            &settings.light_theme_id
        };
        eirvan_theme::builtin_by_id(id)
            .map(|theme| theme.name)
            .unwrap_or_else(|| id.clone())
    }

    pub(super) fn dark_schedule_settings_rows(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let settings = self.shared.settings();
        let row = |id: &'static str,
                   label: &'static str,
                   hint: String,
                   button: Button,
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
                .child(button)
                .id(id)
                .into_any_element()
        };
        let toggle = Button::new("dark-schedule-toggle")
            .ghost()
            .small()
            .flex_none()
            .label(if settings.dark_schedule_enabled {
                t("开")
            } else {
                t("关")
            })
            .selected(settings.dark_schedule_enabled)
            .on_click(cx.listener(|this, _, window, cx| {
                this.dispatch(Command::ToggleDarkSchedule, window, cx);
            }));
        let hour_button =
            |id: &'static str, label: String, command: Command, cx: &mut Context<Self>| {
                Button::new(id)
                    .ghost()
                    .small()
                    .flex_none()
                    .label(label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.dispatch(command.clone(), window, cx);
                    }))
            };
        v_flex()
            .child(row(
                "dark-schedule-row",
                t("深色定时"),
                tf(
                    "每天 {start}:00 到次日 {end}:00 用深色主题，其余时间用浅色主题；开启后手动选主题会改当前时段的槽位。",
                    &[
                        ("start", settings.dark_start.to_string()),
                        ("end", settings.dark_end.to_string()),
                    ],
                ),
                toggle,
                cx,
            ))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .child(hour_button(
                        "dark-start-minus",
                        t("深色开始 −1 小时").to_owned(),
                        Command::DarkScheduleHours(-1, 0),
                        cx,
                    ))
                    .child(hour_button(
                        "dark-start-plus",
                        t("深色开始 +1 小时").to_owned(),
                        Command::DarkScheduleHours(1, 0),
                        cx,
                    ))
                    .child(hour_button(
                        "dark-end-minus",
                        t("深色结束 −1 小时").to_owned(),
                        Command::DarkScheduleHours(0, -1),
                        cx,
                    ))
                    .child(hour_button(
                        "dark-end-plus",
                        t("深色结束 +1 小时").to_owned(),
                        Command::DarkScheduleHours(0, 1),
                        cx,
                    )),
            )
            .child(row(
                "dark-theme-row",
                t("深色主题"),
                t("点右侧在内置深色主题间切换。").to_owned(),
                hour_button(
                    "dark-theme-cycle",
                    self.schedule_theme_name(true),
                    Command::CycleScheduleTheme(true),
                    cx,
                ),
                cx,
            ))
            .child(row(
                "light-theme-row",
                t("浅色主题"),
                t("点右侧在内置浅色主题间切换。").to_owned(),
                hour_button(
                    "light-theme-cycle",
                    self.schedule_theme_name(false),
                    Command::CycleScheduleTheme(false),
                    cx,
                ),
                cx,
            ))
            .into_any_element()
    }
}

impl EditorView {
    // ---- 字体 ----

    pub(super) fn set_font_family(&mut self, target: u8, family: String, cx: &mut Context<Self>) {
        self.shared.update_settings(|settings| match target {
            0 => settings.ui_font_family = family.clone(),
            2 => settings.cn_heading_font_family = family.clone(),
            3 => settings.cn_body_font_family = family.clone(),
            4 => settings.en_heading_font_family = family.clone(),
            5 => settings.en_body_font_family = family.clone(),
            _ => settings.editor_font_family = family.clone(),
        });
        self.shared.apply_fonts(cx);
        self.report(tf("已切换字体：{family}", &[("family", family)]), cx);
        cx.notify();
    }

    pub(super) fn clear_font_family(&mut self, target: u8, cx: &mut Context<Self>) {
        self.shared.update_settings(|settings| match target {
            0 => settings.ui_font_family.clear(),
            2 => settings.cn_heading_font_family.clear(),
            3 => settings.cn_body_font_family.clear(),
            4 => settings.en_heading_font_family.clear(),
            5 => settings.en_body_font_family.clear(),
            _ => settings.editor_font_family.clear(),
        });
        self.shared.apply_fonts(cx);
        self.report(t("已恢复主题默认字体"), cx);
        cx.notify();
    }

    pub(super) fn import_font(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.choose_file(window, cx, |this, path, _window, cx| {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            if font_file_extension(&name).is_none() {
                this.report(t("只支持导入 .ttf / .otf / .ttc 字体文件"), cx);
                return;
            }
            let bytes = match std::fs::read(path) {
                Ok(bytes) => bytes,
                Err(error) => {
                    this.report_error(
                        tf("读字体文件失败：{error}", &[("error", error.to_string())]),
                        cx,
                    );
                    return;
                }
            };
            if font_data_extension(&bytes).is_none() {
                this.report(t("这个文件不是有效的字体文件（文件头对不上）"), cx);
                return;
            }
            if bytes.len() > 64 * 1024 * 1024 {
                this.report(t("字体文件太大（超过 64 MiB）"), cx);
                return;
            }
            let before = cx.text_system().all_font_names();
            if let Err(error) = cx
                .text_system()
                .add_fonts(vec![std::borrow::Cow::Owned(bytes.clone())])
            {
                this.report(
                    tf("字体注册失败：{error}", &[("error", error.to_string())]),
                    cx,
                );
                return;
            }
            let after = cx.text_system().all_font_names();
            let families = new_font_families(&before, &after);
            let family = families.first().cloned().unwrap_or_else(|| name.clone());
            let dest = imported_font_path(&name);
            let saved = dest
                .parent()
                .map(std::fs::create_dir_all)
                .transpose()
                .and_then(|_| std::fs::write(&dest, &bytes));
            if let Err(error) = saved {
                this.report_error(
                    tf("保存字体文件失败：{error}", &[("error", error.to_string())]),
                    cx,
                );
                return;
            }
            this.shared.update_settings(|settings| {
                settings.imported_fonts.retain(|(held, _)| held != &name);
                settings.imported_fonts.push((name.clone(), family.clone()));
            });
            this.font_names_cache = after;
            this.report(
                tf(
                    "已导入字体：{family}（在列表里点「应用」使用）",
                    &[("family", family)],
                ),
                cx,
            );
            cx.notify();
        });
    }

    pub(super) fn delete_imported_font(&mut self, file: String, cx: &mut Context<Self>) {
        let _ = std::fs::remove_file(imported_font_path(&file));
        self.shared.update_settings(|settings| {
            settings.imported_fonts.retain(|(held, _)| held != &file);
        });
        self.report(t("已删除导入的字体文件；已注册的字体重启后才消失"), cx);
        cx.notify();
    }

    /// Settings「编辑」字体与排版：中文/英文 × 标题/正文下拉
    /// (system font list panel), body colour chips, 字号/行距/
    /// 段距 sliders, per-item reset + reset all. Everything
    /// applies live to the preview.
    pub(super) fn font_typography_settings_rows(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let settings = self.shared.settings();
        let fonts: [(u8, &'static str, String); 4] = [
            (
                2,
                t("中文字体 · 标题"),
                settings.cn_heading_font_family.clone(),
            ),
            (
                3,
                t("中文字体 · 正文"),
                settings.cn_body_font_family.clone(),
            ),
            (
                4,
                t("英文字体 · 标题"),
                settings.en_heading_font_family.clone(),
            ),
            (
                5,
                t("英文字体 · 正文"),
                settings.en_body_font_family.clone(),
            ),
        ];
        let mut col = v_flex().gap_1();
        for (target, label, current) in fonts {
            let shown = if current.is_empty() {
                t("默认").to_owned()
            } else {
                current
            };
            col = col.child(
                h_flex()
                    .items_center()
                    .flex_wrap()
                    .gap_2()
                    .py_1()
                    .child(div().flex_1().min_w(px(150.)).text_sm().child(label))
                    .child(
                        Button::new(("font-pick", target as usize))
                            .ghost()
                            .small()
                            .flex_none()
                            .label(format!("{shown} \u{25be}"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.dispatch(Command::OpenFontTarget(target), window, cx);
                            })),
                    )
                    .child(
                        Button::new(("font-reset", target as usize))
                            .ghost()
                            .xsmall()
                            .flex_none()
                            .label(t("重置"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.dispatch(Command::ClearFontFamily(target), window, cx);
                            })),
                    ),
            );
        }
        // Body colour chips + reset.
        let colors: [(&str, &str); 8] = [
            ("", "默认"),
            ("#1f2328", "墨黑"),
            ("#444c56", "深灰"),
            ("#6a737d", "灰"),
            ("#0b5394", "深蓝"),
            ("#137333", "深绿"),
            ("#a50e0e", "暗红"),
            ("#7b2d8b", "紫"),
        ];
        let mut color_row = h_flex().items_center().flex_wrap().gap_1().py_1().child(
            div()
                .flex_1()
                .min_w(px(150.))
                .text_sm()
                .child(t("正文字体颜色")),
        );
        for (color_at, (hex, name)) in colors.into_iter().enumerate() {
            let selected = settings.body_font_color == hex;
            let value = hex.to_owned();
            color_row = color_row.child(
                Button::new(("font-color", color_at))
                    .ghost()
                    .xsmall()
                    .flex_none()
                    .label(t(name))
                    .selected(selected)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.dispatch(Command::SetFontColor(value.clone()), window, cx);
                    })),
            );
        }
        col = col.child(color_row);
        // Sliders: 字号 / 行距 / 段距 (segment bars, click to set).
        let sliders: [(u8, &'static str, f32, f32, f32, String); 3] = [
            (
                0,
                t("字号"),
                settings.editor_font_scale,
                0.7,
                2.0,
                format!("{:.0}%", settings.editor_font_scale * 100.),
            ),
            (
                1,
                t("行距"),
                settings.clamped_editor_line_height(),
                1.1,
                2.4,
                format!("{:.1}", settings.clamped_editor_line_height()),
            ),
            (
                2,
                t("段距"),
                settings.clamped_paragraph_spacing(),
                0.,
                32.,
                format!("{:.0}px", settings.clamped_paragraph_spacing()),
            ),
        ];
        for (which, label, value, min, max, shown) in sliders {
            let mut bar = h_flex().gap_0p5().items_center();
            for seg in 0..20usize {
                let seg_value = min + (max - min) * (seg as f32 + 1.) / 20.;
                let lit = value >= seg_value - (max - min) / 40.;
                bar = bar.child(
                    div()
                        .id(("typo-seg", which as usize * 100 + seg))
                        .w(px(9.))
                        .h(px(14.))
                        .rounded_full()
                        .cursor_pointer()
                        .bg(if lit {
                            cx.theme().primary
                        } else {
                            cx.theme().muted.opacity(0.6)
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.dispatch(Command::TypographySet(which, seg_value), window, cx);
                        })),
                );
            }
            col = col.child(
                h_flex()
                    .items_center()
                    .flex_wrap()
                    .gap_2()
                    .py_1()
                    .child(div().flex_1().min_w(px(150.)).text_sm().child(label))
                    .child(bar)
                    .child(
                        div()
                            .w(px(52.))
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(shown),
                    ),
            );
        }
        col.child(
            h_flex().py_1().child(
                Button::new("typo-reset-all")
                    .ghost()
                    .small()
                    .flex_none()
                    .label(t("字体与排版全部重置"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.dispatch(Command::ResetTypographyFonts, window, cx);
                    })),
            ),
        )
        .into_any_element()
    }

    /// Settings「编辑」提醒框 DIY: title, colour, add/delete.
    /// The ribbon 提示卡 dropdown lists exactly these cards.
    pub(super) fn callout_settings_rows(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let settings = self.shared.settings();
        let palette: [&str; 8] = [
            "#0969da", "#1a7f37", "#8250df", "#9a6700", "#cf222e", "#0f766e", "#57606a", "#bf3989",
        ];
        let mut col = v_flex().gap_1();
        for (index, (id, title, color)) in settings.callouts.iter().enumerate() {
            let swatch = u32::from_str_radix(color.trim_start_matches('#'), 16).unwrap_or(0x57606a);
            let mut row = h_flex()
                .items_center()
                .flex_wrap()
                .gap_2()
                .py_1()
                .child(
                    div()
                        .w(px(12.))
                        .h(px(12.))
                        .rounded_full()
                        .flex_none()
                        .bg(gpui::rgb(swatch)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(120.))
                        .text_sm()
                        .child(format!("{title}  [!{id}]")),
                );
            for (at, hex) in palette.into_iter().enumerate() {
                let value = hex.to_owned();
                let selected = color == hex;
                row = row.child(
                    div()
                        .id(("callout-color", index * 100 + at))
                        .w(px(16.))
                        .h(px(16.))
                        .rounded_full()
                        .cursor_pointer()
                        .flex_none()
                        .bg(gpui::rgb(
                            u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0),
                        ))
                        .when(selected, |this| {
                            this.border_2().border_color(cx.theme().foreground)
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.dispatch(Command::CalloutColor(index, value.clone()), window, cx);
                        })),
                );
            }
            row = row
                .child(
                    Button::new(("callout-rename", index))
                        .ghost()
                        .xsmall()
                        .flex_none()
                        .label(t("改标题"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.dispatch(Command::CalloutRenameBegin(index), window, cx);
                        })),
                )
                .child(
                    Button::new(("callout-delete", index))
                        .ghost()
                        .xsmall()
                        .flex_none()
                        .label(t("删除"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.dispatch(Command::CalloutDelete(index), window, cx);
                        })),
                );
            col = col.child(row);
        }
        if self.callout_editing.is_some() {
            col = col.child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .py_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.))
                            .child(Input::new(&self.callout_title_input).cleanable(true)),
                    )
                    .child(
                        Button::new("callout-rename-save")
                            .primary()
                            .small()
                            .flex_none()
                            .label(t("保存标题"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::CalloutRenameSave, window, cx);
                            })),
                    ),
            );
        }
        col.child(
            h_flex().py_1().child(
                Button::new("callout-add")
                    .ghost()
                    .small()
                    .flex_none()
                    .label(t("+ 添加提醒框"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.dispatch(Command::CalloutAdd, window, cx);
                    })),
            ),
        )
        .into_any_element()
    }

    fn fonts_overlay(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let settings = self.shared.settings();
        let target = self.font_target;
        let current = match target {
            0 => settings.ui_font_family.clone(),
            2 => settings.cn_heading_font_family.clone(),
            3 => settings.cn_body_font_family.clone(),
            4 => settings.en_heading_font_family.clone(),
            5 => settings.en_body_font_family.clone(),
            _ => settings.editor_font_family.clone(),
        };
        let query = self
            .font_search_input
            .read(cx)
            .value()
            .to_string()
            .to_lowercase();
        let matches: Vec<String> = self
            .font_names_cache
            .iter()
            .filter(|name| query.is_empty() || name.to_lowercase().contains(&query))
            .take(80)
            .cloned()
            .collect();
        let total = self.font_names_cache.len();
        writing::writing_shell(self, "fonts", 460., cx)
            .child(writing::panel_header(
                "plus-close-fonts",
                t("字体"),
                gpui_kit_assets::IconName::Type,
                Command::ClosePlusPanel,
                cx,
            ))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(tf(
                        "界面字体：{ui} · 编辑字体：{editor}（空为主题默认）",
                        &[
                            (
                                "ui",
                                if settings.ui_font_family.is_empty() {
                                    t("默认").to_owned()
                                } else {
                                    settings.ui_font_family.clone()
                                },
                            ),
                            (
                                "editor",
                                if settings.editor_font_family.is_empty() {
                                    t("默认").to_owned()
                                } else {
                                    settings.editor_font_family.clone()
                                },
                            ),
                        ],
                    )),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .child(
                        Button::new("font-target-ui")
                            .ghost()
                            .small()
                            .flex_none()
                            .label(t("界面字体"))
                            .selected(target == 0)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::FontTarget(0), window, cx);
                            })),
                    )
                    .child(
                        Button::new("font-target-editor")
                            .ghost()
                            .small()
                            .flex_none()
                            .label(t("编辑字体"))
                            .selected(target == 1)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::FontTarget(1), window, cx);
                            })),
                    )
                    .child(
                        Button::new("font-target-2")
                            .ghost()
                            .small()
                            .flex_none()
                            .label(t("中文标题"))
                            .selected(target == 2)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::FontTarget(2), window, cx);
                            })),
                    )
                    .child(
                        Button::new("font-target-3")
                            .ghost()
                            .small()
                            .flex_none()
                            .label(t("中文正文"))
                            .selected(target == 3)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::FontTarget(3), window, cx);
                            })),
                    )
                    .child(
                        Button::new("font-target-4")
                            .ghost()
                            .small()
                            .flex_none()
                            .label(t("英文标题"))
                            .selected(target == 4)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::FontTarget(4), window, cx);
                            })),
                    )
                    .child(
                        Button::new("font-target-5")
                            .ghost()
                            .small()
                            .flex_none()
                            .label(t("英文正文"))
                            .selected(target == 5)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::FontTarget(5), window, cx);
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("font-clear")
                            .ghost()
                            .small()
                            .flex_none()
                            .label(t("恢复默认"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.dispatch(Command::ClearFontFamily(target), window, cx);
                            })),
                    )
                    .child(
                        Button::new("font-import")
                            .ghost()
                            .small()
                            .flex_none()
                            .label(t("导入字体文件…"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::ImportFont, window, cx);
                            })),
                    ),
            )
            .child(Input::new(&self.font_search_input).cleanable(true))
            .child(
                v_flex()
                    .id("font-list")
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .gap_0p5()
                    .children(matches.into_iter().enumerate().map(|(index, family)| {
                        let applied = family == current;
                        h_flex()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .py_1()
                            .rounded(px(design::radius::ROW))
                            .when(applied, |this| this.bg(cx.theme().accent))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .font_family(family.clone())
                                    .child(family.clone()),
                            )
                            .child(
                                Button::new(("font-apply", index))
                                    .ghost()
                                    .xsmall()
                                    .flex_none()
                                    .label(if applied { t("使用中") } else { t("应用") })
                                    .selected(applied)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.dispatch(
                                            Command::SetFontFamily(target, family.clone()),
                                            window,
                                            cx,
                                        );
                                    })),
                            )
                    })),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(tf(
                        "系统共 {count} 个字体族，列表最多显示 80 个，用搜索缩小范围。编辑字体同时作用于源码区与代码块。",
                        &[("count", total.to_string())],
                    )),
            )
            .when(!settings.imported_fonts.is_empty(), |this| {
                this.child(
                    v_flex()
                        .gap_0p5()
                        .child(div().text_sm().child(t("已导入的字体")))
                        .children(
                            settings
                                .imported_fonts
                                .iter()
                                .enumerate()
                                .map(|(index, (file, family))| {
                                    let file = file.clone();
                                    h_flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .text_sm()
                                                .child(format!("{family}（{file}）")),
                                        )
                                        .child(
                                            Button::new(("font-delete", index))
                                                .ghost()
                                                .xsmall()
                                                .flex_none()
                                                .danger()
                                                .label(t("删除"))
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.dispatch(
                                                            Command::DeleteImportedFont(
                                                                file.clone(),
                                                            ),
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                )),
                                        )
                                }),
                        ),
                )
            })
            .into_any_element()
    }

    // ---- 打印排版预览 ----

    fn print_layout(&self) -> PrintLayout {
        let settings = self.shared.settings();
        PrintLayout {
            paper: match settings.print_paper.as_str() {
                "a5" => Paper::A5,
                "letter" => Paper::Letter,
                _ => Paper::A4,
            },
            landscape: settings.print_landscape,
            margin_mm: MARGIN_PRESETS_MM
                [settings.print_margin_index.min(MARGIN_PRESETS_MM.len() - 1)],
            font_pt: settings.print_font_pt,
            line_height: settings.clamped_editor_line_height(),
        }
    }

    fn print_overlay(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let settings = self.shared.settings();
        let layout = self.print_layout();
        let tab = self.tab();
        let cache_key = (
            tab.id,
            tab.session.revision(),
            format!(
                "{}-{}-{}-{}-{}",
                settings.print_paper,
                settings.print_landscape,
                settings.print_margin_index,
                settings.print_font_pt,
                settings.clamped_editor_line_height()
            ),
        );
        // Only the visible page is cloned out of the cache; a
        // huge document's full pagination stays in the cache.
        let (total, page_index, page) = {
            let mut cache = self.print_cache.borrow_mut();
            if cache.as_ref().is_none_or(|(key, _)| *key != cache_key) {
                *cache = Some((cache_key, paginate(&tab.session.text(), &layout)));
            }
            let pages = cache.as_ref().map(|(_, pages)| pages);
            let total = pages.map_or(1, |pages| pages.len().max(1));
            let page_index = self.print_page.min(total - 1);
            let page = pages
                .and_then(|pages| pages.get(page_index))
                .cloned()
                .unwrap_or_default();
            (total, page_index, page)
        };
        let (paper_w, paper_h) = layout.paper.size_mm(layout.landscape);
        let scale = (520. / paper_w).min(560. / paper_h);
        let sheet_w = paper_w * scale;
        let sheet_h = paper_h * scale;
        let margin_px = layout.margin_mm * scale;
        let font_px = layout.font_pt * 25.4 / 72. * scale;
        let chip = |id: &'static str,
                    label: String,
                    selected: bool,
                    command: Command,
                    cx: &mut Context<Self>| {
            Button::new(id)
                .ghost()
                .xsmall()
                .flex_none()
                .label(label)
                .selected(selected)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.dispatch(command.clone(), window, cx);
                }))
        };
        writing::writing_shell(self, "print", 640., cx)
            .child(writing::panel_header(
                "plus-close-print",
                t("打印排版预览"),
                gpui_kit_assets::IconName::Printer,
                Command::ClosePlusPanel,
                cx,
            ))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .children(Paper::ALL.into_iter().enumerate().map(|(index, paper)| {
                        chip(
                            match index {
                                0 => "print-paper-a4",
                                1 => "print-paper-a5",
                                _ => "print-paper-letter",
                            },
                            paper.label().to_owned(),
                            layout.paper == paper,
                            Command::PrintPaper(index as u8),
                            cx,
                        )
                    }))
                    .child(chip(
                        "print-landscape",
                        if settings.print_landscape {
                            t("横向").to_owned()
                        } else {
                            t("纵向").to_owned()
                        },
                        settings.print_landscape,
                        Command::PrintToggleLandscape,
                        cx,
                    ))
                    .child(chip(
                        "print-margin",
                        tf(
                            "页边距 {mm}mm",
                            &[("mm", format!("{:.0}", layout.margin_mm))],
                        ),
                        false,
                        Command::PrintMargin,
                        cx,
                    ))
                    .child(chip(
                        "print-font-minus",
                        "A−".to_owned(),
                        false,
                        Command::PrintFontStep(-1),
                        cx,
                    ))
                    .child(
                        div()
                            .text_sm()
                            .child(format!("{:.0}pt", layout.font_pt)),
                    )
                    .child(chip(
                        "print-font-plus",
                        "A+".to_owned(),
                        false,
                        Command::PrintFontStep(1),
                        cx,
                    ))
                    .child(chip(
                        "print-header-footer",
                        t("页眉页脚").to_owned(),
                        settings.print_header_footer,
                        Command::PrintToggleHeaderFooter,
                        cx,
                    )),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(chip(
                        "print-prev",
                        t("上一页").to_owned(),
                        false,
                        Command::PrintNav(-1),
                        cx,
                    ))
                    .child(div().text_sm().child(tf(
                        "第 {page} / {total} 页",
                        &[
                            ("page", (page_index + 1).to_string()),
                            ("total", total.to_string()),
                        ],
                    )))
                    .child(chip(
                        "print-next",
                        t("下一页").to_owned(),
                        false,
                        Command::PrintNav(1),
                        cx,
                    ))
                    .child(div().flex_1())
                    .child(
                        Button::new("print-export-pdf")
                            .ghost()
                            .small()
                            .flex_none()
                            .label(t("导出 PDF 打印"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::ExportPdf, window, cx);
                            })),
                    ),
            )
            .child(
                h_flex().justify_center().child(
                    v_flex()
                        .w(px(sheet_w))
                        .h(px(sheet_h))
                        .flex_none()
                        .overflow_hidden()
                        .bg(rgb(0xffffff))
                        .text_color(rgb(0x16181d))
                        .shadow_md()
                        .px(px(margin_px))
                        .py(px(margin_px * 0.7))
                        .when(settings.print_header_footer, |this| {
                            this.child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(0x8a8f98))
                                    .child(self.document_name()),
                            )
                        })
                        .child(
                            v_flex()
                                .flex_1()
                                .min_h_0()
                                .overflow_hidden()
                                .children(page.into_iter().map(|line| {
                                    let size = match line.kind {
                                        1 => font_px * 1.7,
                                        2 => font_px * 1.45,
                                        3..=6 => font_px * 1.2,
                                        _ => font_px,
                                    };
                                    div()
                                        .text_size(px(size.max(6.)))
                                        .line_height(px(
                                            (size * layout.line_height).max(8.),
                                        ))
                                        .when((1..=6).contains(&line.kind), |this| {
                                            this.font_weight(gpui::FontWeight::BOLD)
                                        })
                                        .when(line.kind == 7, |this| {
                                            this.font_family(
                                                cx.theme().mono_font_family.clone(),
                                            )
                                        })
                                        .child(if line.blank {
                                            " ".to_owned()
                                        } else {
                                            line.text
                                        })
                                })),
                        )
                        .when(settings.print_header_footer, |this| {
                            this.child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(0x8a8f98))
                                    .flex()
                                    .justify_center()
                                    .child(format!("{} / {}", page_index + 1, total)),
                            )
                        }),
                ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(
                        "分页是排版估算（按字宽折行），用来检查页数与断页位置；真正打印请导出 PDF 后用系统打印。行距跟随编辑区行距设置。",
                    )),
            )
            .into_any_element()
    }

    pub(super) fn print_command(&mut self, command: &Command, cx: &mut Context<Self>) {
        match command {
            Command::PrintPaper(index) => {
                let id = ["a4", "a5", "letter"][(*index as usize).min(2)];
                self.shared
                    .update_settings(|settings| settings.print_paper = id.to_owned());
            }
            Command::PrintToggleLandscape => {
                self.shared.update_settings(|settings| {
                    settings.print_landscape = !settings.print_landscape;
                });
            }
            Command::PrintMargin => {
                self.shared.update_settings(|settings| {
                    settings.print_margin_index =
                        (settings.print_margin_index + 1) % MARGIN_PRESETS_MM.len();
                });
            }
            Command::PrintFontStep(steps) => {
                let current = self.shared.settings().print_font_pt;
                let index = FONT_SIZES_PT
                    .iter()
                    .position(|size| (*size - current).abs() < 0.1)
                    .unwrap_or(2);
                let next = (index as i32 + steps).clamp(0, FONT_SIZES_PT.len() as i32 - 1) as usize;
                self.shared.update_settings(|settings| {
                    settings.print_font_pt = FONT_SIZES_PT[next];
                });
            }
            Command::PrintToggleHeaderFooter => {
                self.shared.update_settings(|settings| {
                    settings.print_header_footer = !settings.print_header_footer;
                });
            }
            Command::PrintNav(delta) => {
                self.print_page = (self.print_page as i32 + delta).max(0) as usize;
            }
            _ => {}
        }
        if !matches!(command, Command::PrintNav(_)) {
            self.print_page = 0;
        }
        cx.notify();
    }
}

impl EditorView {
    // ---- 快捷键自定义 ----

    pub(super) fn keybind_start_record(&mut self, action_id: String, cx: &mut Context<Self>) {
        self.keys_recording = Some(action_id);
        // Intercept before the keymap so the recorded combo does
        // not also fire its current command.
        let entity = cx.entity().downgrade();
        self.keys_interceptor = Some(cx.intercept_keystrokes(move |event, _window, cx| {
            cx.stop_propagation();
            let keystroke = &event.keystroke;
            let (ctrl, alt, shift, platform, key) = (
                keystroke.modifiers.control,
                keystroke.modifiers.alt,
                keystroke.modifiers.shift,
                keystroke.modifiers.platform,
                keystroke.key.clone(),
            );
            let entity = entity.clone();
            cx.defer(move |cx| {
                if let Some(entity) = entity.upgrade() {
                    entity.update(cx, |this, cx| {
                        // Dispatch needs a window; recording is
                        // panel-local state, so route through
                        // the same handler dispatch calls.
                        this.keybind_recorded(ctrl, alt, shift, platform, &key, cx);
                    });
                }
            });
        }));
        self.report(
            t("按下新的组合键（Esc 取消，需要带 Ctrl/Alt/Win，F 键可单独用）"),
            cx,
        );
        cx.notify();
    }

    pub(super) fn keybind_recorded(
        &mut self,
        ctrl: bool,
        alt: bool,
        shift: bool,
        platform: bool,
        key: &str,
        cx: &mut Context<Self>,
    ) {
        if !self.feature("keybindings", cx) {
            self.keys_recording = None;
            self.keys_interceptor = None;
            self.report(t("该功能已被远程关闭"), cx);
            return;
        }
        let Some(action_id) = self.keys_recording.clone() else {
            return;
        };
        if key == "escape" && !ctrl && !alt && !shift && !platform {
            self.keys_recording = None;
            self.keys_interceptor = None;
            self.report(t("已取消录制"), cx);
            cx.notify();
            return;
        }
        let Some(keystroke) = normalize_keystroke(ctrl, alt, shift, platform, key) else {
            self.report(
                t("这个组合不能用：需要带 Ctrl/Alt/Win（F 键可单独用），继续按…"),
                cx,
            );
            cx.notify();
            return;
        };
        let settings = self.shared.settings();
        if let Some(owner) = keystroke_conflict(
            &settings.keybinding_overrides,
            KEYBIND_CATALOG,
            &action_id,
            &keystroke,
        ) {
            self.report(
                tf(
                    "{key} 已被「{owner}」占用，换一个组合（Esc 取消）",
                    &[
                        ("key", keystroke_label(&keystroke)),
                        ("owner", t(owner).to_owned()),
                    ],
                ),
                cx,
            );
            cx.notify();
            return;
        }
        self.shared.update_settings(|settings| {
            set_keybinding_override(
                &mut settings.keybinding_overrides,
                &action_id,
                Some(&keystroke),
            );
        });
        self.keys_recording = None;
        self.keys_interceptor = None;
        self.shared.apply_keybindings(cx);
        self.report(
            tf(
                "快捷键已改为 {key}，立刻生效",
                &[("key", keystroke_label(&keystroke))],
            ),
            cx,
        );
        cx.notify();
    }

    pub(super) fn keybind_change(
        &mut self,
        action_id: &str,
        keystroke: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        self.shared.update_settings(|settings| {
            set_keybinding_override(&mut settings.keybinding_overrides, action_id, keystroke);
        });
        self.shared.apply_keybindings(cx);
        cx.notify();
    }

    fn keys_overlay(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let settings = self.shared.settings();
        let query = self
            .keys_search_input
            .read(cx)
            .value()
            .to_string()
            .to_lowercase();
        writing::writing_shell(self, "keys", 520., cx)
            .child(writing::panel_header(
                "plus-close-keys",
                t("快捷键自定义"),
                gpui_kit_assets::IconName::Keyboard,
                Command::ClosePlusPanel,
                cx,
            ))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.keys_search_input).cleanable(true)))
                    .child(
                        Button::new("keybind-reset-all")
                            .ghost()
                            .small()
                            .flex_none()
                            .label(t("全部恢复默认"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::KeybindResetAll, window, cx);
                            })),
                    ),
            )
            .when(self.keys_recording.is_some(), |this| {
                this.child(
                    div()
                        .p_2()
                        .rounded(px(design::radius::ROW))
                        .bg(cx.theme().accent)
                        .text_sm()
                        .child(t("按下新的组合键（Esc 取消，需要带 Ctrl/Alt/Win，F 键可单独用）")),
                )
            })
            .child(
                v_flex()
                    .id("keybind-list")
                    .max_h(px(420.))
                    .overflow_y_scroll()
                    .gap_0p5()
                    .children(
                        KEYBIND_CATALOG
                            .iter()
                            .filter(|(_, label, _)| {
                                query.is_empty()
                                    || t(label).to_lowercase().contains(&query)
                                    || label.contains(&query)
                            })
                            .enumerate()
                            .map(|(index, (id, label, default))| {
                                let effective = effective_keystroke(
                                    &settings.keybinding_overrides,
                                    id,
                                    default,
                                )
                                .to_owned();
                                let customized = effective != *default;
                                let recording =
                                    self.keys_recording.as_deref() == Some(*id);
                                h_flex()
                                    .items_center()
                                    .gap_2()
                                    .px_2()
                                    .py_1()
                                    .rounded(px(design::radius::ROW))
                                    .when(recording, |this| this.bg(cx.theme().accent))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .text_sm()
                                            .child(t(label)),
                                    )
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(if customized {
                                                cx.theme().primary
                                            } else {
                                                cx.theme().muted_foreground
                                            })
                                            .child(keystroke_label(&effective)),
                                    )
                                    .child(
                                        Button::new(("keybind-record", index))
                                            .ghost()
                                            .xsmall()
                                            .flex_none()
                                            .label(if recording {
                                                t("录制中…")
                                            } else {
                                                t("录制")
                                            })
                                            .selected(recording)
                                            .on_click(cx.listener({
                                                let id = (*id).to_owned();
                                                move |this, _, window, cx| {
                                                    this.dispatch(
                                                        Command::KeybindRecord(id.clone()),
                                                        window,
                                                        cx,
                                                    );
                                                }
                                            })),
                                    )
                                    .child(
                                        Button::new(("keybind-disable", index))
                                            .ghost()
                                            .xsmall()
                                            .flex_none()
                                            .label(t("禁用"))
                                            .on_click(cx.listener({
                                                let id = (*id).to_owned();
                                                move |this, _, window, cx| {
                                                    this.dispatch(
                                                        Command::KeybindDisable(id.clone()),
                                                        window,
                                                        cx,
                                                    );
                                                }
                                            })),
                                    )
                                    .when(customized, |this| {
                                        this.child(
                                            Button::new(("keybind-reset", index))
                                                .ghost()
                                                .xsmall()
                                                .flex_none()
                                                .label(t("恢复默认"))
                                                .on_click(cx.listener({
                                                    let id = (*id).to_owned();
                                                    move |this, _, window, cx| {
                                                        this.dispatch(
                                                            Command::KeybindReset(id.clone()),
                                                            window,
                                                            cx,
                                                        );
                                                    }
                                                })),
                                        )
                                    })
                            }),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(
                        "改键立刻生效并重启保留；冲突的组合会被拒绝并指出占用者。文件区的复制/粘贴/删除等上下文快捷键不在此列。",
                    )),
            )
            .into_any_element()
    }

    // ---- 工作区快照 ----

    fn capture_snapshot(&self, name: String, cx: &App) -> Result<WorkspaceSnapshot, String> {
        Ok(WorkspaceSnapshot {
            name,
            created_at: now_secs(),
            layout_json: self.layout_file(cx).to_json()?,
            tabs: self
                .tabs
                .iter()
                .filter_map(|tab| tab.session.path())
                .map(|path| path.to_string_lossy().into_owned())
                .collect(),
            active_tab: self
                .tab()
                .session
                .path()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default(),
            vault: self
                .vault
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default(),
        })
    }

    pub(super) fn snapshot_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.snapshot_name_input.read(cx).value().trim().to_owned();
        let name = if typed.is_empty() {
            tf(
                "快照 {time}",
                &[("time", format_modified(now_secs(), local_utc_offset_secs()))],
            )
        } else {
            typed
        };
        self.snapshot_store(name, window, cx);
    }

    pub(super) fn snapshot_store(
        &mut self,
        name: String,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let snapshot = match self.capture_snapshot(name.clone(), cx) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                self.report(error, cx);
                return;
            }
        };
        let mut store = load_snapshots();
        store.upsert(snapshot);
        match save_snapshots(&store) {
            Ok(()) => {
                self.snapshots_cache = store.snapshots;
                self.report(tf("已保存工作区快照：{name}", &[("name", name)]), cx);
            }
            Err(error) => self.report_error(tf("保存快照失败：{error}", &[("error", error)]), cx),
        }
        cx.notify();
    }

    pub(super) fn snapshot_delete(&mut self, name: String, cx: &mut Context<Self>) {
        let mut store = load_snapshots();
        store.remove(&name);
        match save_snapshots(&store) {
            Ok(()) => {
                self.snapshots_cache = store.snapshots;
                self.report(tf("已删除快照：{name}", &[("name", name)]), cx);
            }
            Err(error) => self.report_error(tf("删除快照失败：{error}", &[("error", error)]), cx),
        }
        cx.notify();
    }

    /// Restores layout + vault + tabs. Never closes existing
    /// tabs: missing snapshot tabs open alongside, so unsaved
    /// work cannot be lost by restoring.
    pub(super) fn snapshot_restore(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let store = load_snapshots();
        let Some(snapshot) = store.get(&name).cloned() else {
            self.report(t("这个快照已不存在，刷新列表再试"), cx);
            self.snapshots_cache = store.snapshots;
            cx.notify();
            return;
        };
        if self.feature("dock", cx) {
            match LayoutFile::parse(&snapshot.layout_json) {
                Ok(mut file) => {
                    file.migrate_side_docks();
                    self.left_desired = file.left_open;
                    self.right_desired = file.right_open;
                    self.minimized = file.minimized_panels();
                    self.panel_memory = file.panel_memory.clone();
                    let loaded = self
                        .dock
                        .update(cx, |dock, cx| dock.load(file.dock, window, cx));
                    if loaded.is_ok() {
                        self.minimized
                            .retain(|(kind, _)| self.panels.is_present(*kind));
                        self.apply_drawer_visibility(window, cx);
                        self.sync_dock_state(cx);
                        self.save_layout_now(cx);
                    }
                }
                Err(error) => {
                    self.report(
                        tf("快照布局损坏，只恢复标签页：{error}", &[("error", error)]),
                        cx,
                    );
                }
            }
        }
        if !snapshot.vault.is_empty() {
            let vault = PathBuf::from(&snapshot.vault);
            if vault.is_dir() && self.vault.as_ref() != Some(&vault) {
                self.set_vault(vault, cx);
            }
        }
        let mut opened = 0usize;
        let mut missing = 0usize;
        for tab_path in &snapshot.tabs {
            let path = PathBuf::from(tab_path);
            if !path.is_file() {
                missing += 1;
                continue;
            }
            let already = self.tabs.iter().any(|tab| {
                tab.session
                    .path()
                    .is_some_and(|open| canonical_key(open) == canonical_key(&path))
            });
            if !already {
                self.open_path(&path, window, cx);
                opened += 1;
            }
        }
        if !snapshot.active_tab.is_empty() {
            let active = PathBuf::from(&snapshot.active_tab);
            if let Some(index) = self.tabs.iter().position(|tab| {
                tab.session
                    .path()
                    .is_some_and(|open| canonical_key(open) == canonical_key(&active))
            }) {
                self.activate_tab(index, window, cx);
            }
        }
        self.plus_panel = None;
        self.report(
            tf(
                "已恢复快照「{name}」：新打开 {opened} 个标签页{missing}",
                &[
                    ("name", name),
                    ("opened", opened.to_string()),
                    (
                        "missing",
                        if missing > 0 {
                            tf(
                                "，{count} 个文件已不在原处跳过",
                                &[("count", missing.to_string())],
                            )
                        } else {
                            String::new()
                        },
                    ),
                ],
            ),
            cx,
        );
        cx.notify();
    }

    fn snapshots_overlay(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        writing::writing_shell(self, "snapshots", 520., cx)
            .child(writing::panel_header(
                "plus-close-snapshots",
                t("工作区快照"),
                gpui_kit_assets::IconName::Camera,
                Command::ClosePlusPanel,
                cx,
            ))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
.child(Input::new(&self.snapshot_name_input).cleanable(true)),
                    )
                    .child(
                        Button::new("snapshot-save")
                            .small()
                            .flex_none()
                            .label(t("保存当前工作区"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::SnapshotSave, window, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(
                        "快照记下工作区布局、打开的标签页和仓库；恢复时补开缺的标签页，不会关掉现有标签页，未保存内容不受影响。同名保存即覆盖。",
                    )),
            )
            .child(
                v_flex()
                    .id("snapshot-list")
                    .max_h(px(380.))
                    .overflow_y_scroll()
                    .gap_1()
                    .when(self.snapshots_cache.is_empty(), |this| {
                        this.child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(t("还没有快照。摆好工作区后点「保存当前工作区」。")),
                        )
                    })
                    .children(
                        self.snapshots_cache
                            .iter()
                            .enumerate()
                            .map(|(index, snapshot)| {
                                let name = snapshot.name.clone();
                                v_flex()
                                    .gap_0p5()
                                    .p_2()
                                    .rounded(px(design::radius::ROW))
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .overflow_hidden()
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .child(snapshot.name.clone()),
                                            )
                                            .child(
                                                Button::new(("snapshot-restore", index))
                                                    .ghost()
                                                    .xsmall()
                                                    .flex_none()
                                                    .label(t("恢复"))
                                                    .on_click(cx.listener({
                                                        let name = name.clone();
                                                        move |this, _, window, cx| {
                                                            this.dispatch(
                                                                Command::SnapshotRestore(
                                                                    name.clone(),
                                                                ),
                                                                window,
                                                                cx,
                                                            );
                                                        }
                                                    })),
                                            )
                                            .child(
                                                Button::new(("snapshot-overwrite", index))
                                                    .ghost()
                                                    .xsmall()
                                                    .flex_none()
                                                    .label(t("覆盖"))
                                                    .on_click(cx.listener({
                                                        let name = name.clone();
                                                        move |this, _, window, cx| {
                                                            this.dispatch(
                                                                Command::SnapshotOverwrite(
                                                                    name.clone(),
                                                                ),
                                                                window,
                                                                cx,
                                                            );
                                                        }
                                                    })),
                                            )
                                            .child(
                                                Button::new(("snapshot-delete", index))
                                                    .ghost()
                                                    .xsmall()
                                                    .flex_none()
                                                    .danger()
                                                    .label(t("删除"))
                                                    .on_click(cx.listener(move |this, _, window, cx| {
                                                        this.dispatch(
                                                            Command::SnapshotDelete(
                                                                name.clone(),
                                                            ),
                                                            window,
                                                            cx,
                                                        );
                                                    })),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(tf(
                                                "{time} · {count} 个标签页{vault}",
                                                &[
                                                    (
                                                        "time",
                                                        format_modified(
                                                            snapshot.created_at,
                                                            local_utc_offset_secs(),
                                                        ),
                                                    ),
                                                    (
                                                        "count",
                                                        snapshot.tabs.len().to_string(),
                                                    ),
                                                    (
                                                        "vault",
                                                        if snapshot.vault.is_empty() {
                                                            String::new()
                                                        } else {
                                                            format!(" · {}", snapshot.vault)
                                                        },
                                                    ),
                                                ],
                                            )),
                                    )
                            }),
                    ),
            )
            .into_any_element()
    }

    // ---- 通知中心 ----

    fn notifications_overlay(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let settings = self.shared.settings();
        let store = self.shared.notifications.borrow();
        let filter = self.notif_filter;
        let items: Vec<_> = store
            .items
            .iter()
            .filter(|item| match filter {
                1 => !item.read,
                2 => item.error,
                _ => true,
            })
            .cloned()
            .collect();
        let total = store.items.len();
        drop(store);
        writing::writing_shell(self, "notifications", 480., cx)
            .child(writing::panel_header(
                "plus-close-notifications",
                t("通知中心"),
                gpui_kit_assets::IconName::BellRing,
                Command::ClosePlusPanel,
                cx,
            ))
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .children(
                        [(0u8, t("全部")), (1, t("未读")), (2, t("错误"))]
                            .into_iter()
                            .map(|(value, label)| {
                                Button::new(("notif-filter", value as usize))
                                    .ghost()
                                    .xsmall()
                                    .flex_none()
                                    .label(label)
                                    .selected(filter == value)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.dispatch(Command::NotifFilter(value), window, cx);
                                    }))
                            }),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("notif-clear")
                            .ghost()
                            .xsmall()
                            .flex_none()
                            .danger()
                            .label(t("清空"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::NotifClear, window, cx);
                            })),
                    ),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .child(
                        Button::new("notif-toggle")
                            .ghost()
                            .xsmall()
                            .flex_none()
                            .label(if settings.notifications_enabled {
                                t("记录通知：开")
                            } else {
                                t("记录通知：关")
                            })
                            .selected(settings.notifications_enabled)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::ToggleNotifications, window, cx);
                            })),
                    )
                    .child(
                        Button::new("notif-errors-only")
                            .ghost()
                            .xsmall()
                            .flex_none()
                            .label(t("只记错误"))
                            .selected(settings.notifications_errors_only)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::ToggleNotifErrorsOnly, window, cx);
                            })),
                    ),
            )
            .child(
                v_flex()
                    .id("notif-list")
                    .max_h(px(400.))
                    .overflow_y_scroll()
                    .gap_1()
                    .when(items.is_empty(), |this| {
                        this.child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(t("暂无通知。状态栏的提示会记在这里，错过也能回看。")),
                        )
                    })
                    .children(items.into_iter().enumerate().map(|(index, item)| {
                        let id = item.id;
                        h_flex()
                            .items_start()
                            .gap_2()
                            .p_2()
                            .rounded(px(design::radius::ROW))
                            .border_1()
                            .border_color(if item.error {
                                cx.theme().danger
                            } else {
                                cx.theme().border
                            })
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_0p5()
                                    .child(div().text_sm().child(item.text.clone()))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(format_modified(
                                                item.at,
                                                local_utc_offset_secs(),
                                            )),
                                    ),
                            )
                            .child(
                                Button::new(("notif-copy", index))
                                    .ghost()
                                    .xsmall()
                                    .flex_none()
                                    .label(t("复制"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.dispatch(Command::NotifCopy(id), window, cx);
                                    })),
                            )
                            .child(
                                Button::new(("notif-remove", index))
                                    .ghost()
                                    .xsmall()
                                    .flex_none()
                                    .icon(gpui_kit_assets::IconName::Close)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.dispatch(Command::NotifRemove(id), window, cx);
                                    })),
                            )
                    })),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(tf(
                        "共 {count} 条，只存在本次运行的内存里，重启清空；公告在菜单栏铃铛里。",
                        &[("count", total.to_string())],
                    )),
            )
            .into_any_element()
    }

    /// Menu-bar notification bell with unread badge, beside the
    /// announcement bell.
    pub(super) fn notification_bell(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let unread = self.shared.unread_notifications();
        let label = if unread > 0 {
            tf(
                "通知中心（{unread} 条未读）",
                &[("unread", unread.to_string())],
            )
        } else {
            t("通知中心").to_owned()
        };
        div()
            .relative()
            .flex_none()
            .child(
                Button::new("notifications")
                    .ghost()
                    .small()
                    .flex_none()
                    .icon(gpui_kit_assets::IconName::BellRing)
                    .accessibility_label(label.clone())
                    .tooltip(label)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.dispatch(Command::OpenNotifications, window, cx);
                    })),
            )
            .children((unread > 0).then(|| {
                div()
                    .absolute()
                    .top(px(-4.))
                    .right(px(-4.))
                    .min_w(px(16.))
                    .h(px(16.))
                    .px_0p5()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(cx.theme().danger)
                    .text_color(cx.theme().danger_foreground)
                    .text_xs()
                    .child(format!("{unread}"))
            }))
    }

    pub(super) fn plus_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        match self.plus_panel? {
            PlusPanel::Fonts if self.feature("font_manager", cx) => Some(self.fonts_overlay(cx)),
            PlusPanel::Print if self.feature("print_preview", cx) => Some(self.print_overlay(cx)),
            PlusPanel::Keys if self.feature("keybindings", cx) => Some(self.keys_overlay(cx)),
            PlusPanel::Snapshots if self.feature("workspace_snapshots", cx) => {
                Some(self.snapshots_overlay(cx))
            }
            PlusPanel::Notifications if self.feature("notification_center", cx) => {
                Some(self.notifications_overlay(cx))
            }
            _ => None,
        }
    }

    /// Settings rows for the six tools (dark schedule has its
    /// own section above; this covers the rest as openers).
    pub(super) fn plus_settings_rows(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let settings = self.shared.settings();
        let row = |id: &'static str,
                   label: &'static str,
                   hint: String,
                   button_label: &'static str,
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
                        .label(button_label)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.dispatch(command.clone(), window, cx);
                        })),
                )
                .into_any_element()
        };
        v_flex()
            .when(self.feature("font_manager", cx), |this| {
                this.child(row(
                    "settings-fonts",
                    t("字体"),
                    tf(
                        "界面字体 {ui} · 编辑字体 {editor}，可导入字体文件。",
                        &[
                            (
                                "ui",
                                if settings.ui_font_family.is_empty() {
                                    t("默认").to_owned()
                                } else {
                                    settings.ui_font_family.clone()
                                },
                            ),
                            (
                                "editor",
                                if settings.editor_font_family.is_empty() {
                                    t("默认").to_owned()
                                } else {
                                    settings.editor_font_family.clone()
                                },
                            ),
                        ],
                    ),
                    t("打开"),
                    Command::OpenFontManager,
                    cx,
                ))
            })
            .when(self.feature("keybindings", cx), |this| {
                this.child(row(
                    "settings-keybindings",
                    t("快捷键自定义"),
                    tf(
                        "已改 {count} 个快捷键，录制改键立刻生效。",
                        &[("count", settings.keybinding_overrides.len().to_string())],
                    ),
                    t("打开"),
                    Command::OpenKeybindings,
                    cx,
                ))
            })
            .when(self.feature("workspace_snapshots", cx), |this| {
                this.child(row(
                    "settings-snapshots",
                    t("工作区快照"),
                    t("命名保存布局+标签页+仓库，一键恢复。").to_owned(),
                    t("打开"),
                    Command::OpenSnapshots,
                    cx,
                ))
            })
            .when(self.feature("notification_center", cx), |this| {
                this.child(row(
                    "settings-notifications",
                    t("通知中心"),
                    t("状态提示历史与未读标记，也在菜单栏铃铛旁。").to_owned(),
                    t("打开"),
                    Command::OpenNotifications,
                    cx,
                ))
            })
            .when(self.feature("print_preview", cx), |this| {
                this.child(row(
                    "settings-print",
                    t("打印排版预览"),
                    t("纸张/页边距/字号分页预览，Ctrl+P。").to_owned(),
                    t("打开"),
                    Command::OpenPrintPreview,
                    cx,
                ))
            })
            .when(self.feature("van_password", cx), |this| {
                this.child(row(
                    "settings-van-password",
                    t("给 .van 设置密码"),
                    t("给单个 .van 设置密码，整个文件一起加密。").to_owned(),
                    t("打开"),
                    Command::OpenVanPassword,
                    cx,
                ))
            })
            .when(self.feature("export_watermark", cx), |this| {
                this.child(row(
                    "settings-watermark",
                    t("水印导出"),
                    t("导出 PDF/Word 时每页斜排水印文字。").to_owned(),
                    t("打开"),
                    Command::OpenWatermarkExport,
                    cx,
                ))
            })
            .when(self.feature("word_count_chart", cx), |this| {
                this.child(row(
                    "settings-word-chart",
                    t("字数统计图表"),
                    t("近 7/14/30 天每天新写的字数柱状图。").to_owned(),
                    t("打开"),
                    Command::OpenWordChart,
                    cx,
                ))
            })
            .when(self.feature("plugin_dev_docs", cx), |this| {
                this.child(row(
                    "settings-plugin-docs",
                    t("插件开发文档"),
                    t("应用内插件开发说明与示例清单。").to_owned(),
                    t("打开"),
                    Command::OpenPluginDocs,
                    cx,
                ))
            })
            .into_any_element()
    }
}
