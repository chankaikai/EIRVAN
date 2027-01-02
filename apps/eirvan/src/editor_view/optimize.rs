//! Optimization pass （设置重做 + 优化批）: categorized settings
//! with search, auto-save, accessibility switches, first-run
//! onboarding, the performance panel, human-readable errors and
//! lazy store catalogs. Pure logic lives in
//! `eirvan_settings::optimize`; every entry point funnels through
//! `Command` dispatch so the registry switches (`auto_save` /
//! `accessibility` / `onboarding` / `performance_panel` /
//! `human_errors`, plus `settings` for the page itself) gate menu,
//! ribbon, right-click, shortcuts, settings and tool search alike.
//! Closing the onboarding card is exempt in dispatch so a remote
//! switch can never trap a first-run user behind it.
//!
//! Boundaries stated in the guide: auto-save only writes documents
//! that already have a path (untitled buffers are never turned
//! into files behind the user's back) and never overwrites a file
//! another program changed (the normal save path checks that);
//! the performance panel's memory number is an estimate of what
//! the app itself holds, not a system measurement; reduce-motion
//! stops decorative animation (delete particles), it does not
//! change editing behaviour.

use super::*;
use eirvan_settings::optimize::{
    auto_save_due, format_bytes, fps_from_frame_ms, human_error, memory_estimate_bytes,
    settings_search_matches,
};

/// Settings categories in nav order: 界面 / 主题 / 编辑 /
/// 文件与同步 / 插件 / 资源包 / 更新 / 关于. Theme is its own
/// category (cards + store + dark schedule). Indices are the
/// `settings_category` state.
pub(super) const SETTINGS_CATEGORIES: [&str; 9] = [
    "界面",
    "主题",
    "编辑",
    "文件与同步",
    "插件",
    "资源包",
    "更新",
    "关于",
    "AI 模型",
];

/// Every settings section as (category index, search keywords).
/// The settings page wraps each section in a visibility check with
/// the same keywords; this table drives the "no results" empty
/// state, so keep the two in sync when adding a section.
pub(super) const SETTINGS_SECTIONS: &[(u8, &str)] = &[
    (6, "更新 检查更新 版本 update version check"),
    (2, "编辑 保留上次状态 源码 预览 edit mode"),
    (2, "自动保存 autosave auto save interval 间隔"),
    (3, "文件 合并文档 保留源文件 file merge"),
    (
        0,
        "界面 语言 删除粒子 文档库大小 选项卡 背景 布局 缤纷多彩 配色 窗口按钮 红黄绿 language background layout ribbon colorful window controls",
    ),
    (
        0,
        "无障碍 减少动效 大字 高对比度 动画效果 accessibility reduce motion large text contrast animation",
    ),
    (1, "主题商店 theme store"),
    (
        1,
        "频谱 氛围频谱 样式 颜色 柱状 波形 圆环 圆点 镜像 spectrum bars wave ring dots mirror color",
    ),
    (4, "插件 plugin"),
    (4, "插件商店 plugin store"),
    (0, "声音 氛围音 ambient sound"),
    (3, "数据 日志 导出 导入 崩溃 data log export import crash"),
    (3, "webdav 同步 sync"),
    (2, "ocr 图片识别 image"),
    (
        8,
        "ai 模型配置 续写 润色 接入 服务商 接口 模型 上下文 发送范围 温度 超时 流式 测试连接 writing provider endpoint model temperature stream",
    ),
    (2, "触控板 手势 touchpad gestures"),
    (0, "护眼 夜间 恢复 night eye session restore"),
    (
        5,
        "资源包 词典 翻译 选中自动翻译 resource packs dictionary translate popup",
    ),
    (2, "字号 行距 快捷短语 font line height phrases"),
    (7, "指南 手册 翻书声 guide manual"),
    (7, "关于 设备码 about device code"),
    (7, "性能 帧率 内存 缓存 启动 performance fps memory cache"),
    (7, "反馈 feedback"),
    (
        7,
        "系统集成 安装 文件关联 右键菜单 开机启动 快捷方式 卸载 默认应用 system integration install file association context menu auto start shortcut uninstall",
    ),
    (7, "账号 登录 注册 恢复码 account login register recovery"),
    (7, "激活 试用 兑换码 activation trial redeem code"),
    (
        7,
        "客服 联系方式 QQ 微信 邮箱 邀请好友 support contact invite",
    ),
    (1, "深色定时 夜间 主题 自动切换 dark schedule night theme"),
    (
        0,
        "字体 快捷键 快照 通知 打印 font keybinding shortcut snapshot notification print",
    ),
];

impl EditorView {
    /// Section visibility on the settings page: with no search
    /// query only the selected category shows; while searching,
    /// matching sections from every category show.
    pub(super) fn settings_section_visible(
        &self,
        category: u8,
        keywords: &str,
        query: &str,
    ) -> bool {
        if query.trim().is_empty() {
            category == self.settings_category
        } else {
            settings_search_matches(query, "", keywords)
                || eirvan_document::search_matches_pinyin(query, keywords)
        }
    }

    /// One multi-item settings group as a fold （设置多级折叠）:
    /// collapsed it is a single card — colourful dot, title,
    /// one-line intro, chevron — and clicking the header (or
    /// Enter/Space on it) expands every sub-setting inside,
    /// indented under a hairline so the hierarchy reads at a
    /// glance. While searching, folds are forced open: a hit
    /// must never hide inside a collapsed group. The toggle
    /// goes through dispatch (`settings` switch), like every
    /// other settings entry point.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn settings_fold(
        &self,
        id: &'static str,
        title: &'static str,
        intro: &'static str,
        searching: bool,
        body: gpui::AnyElement,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let open = searching || self.settings_folds_open.contains(&id);
        let focus = self.a11y_focus(id, cx);
        let ring = cx.theme().ring;
        v_flex()
            .w_full()
            .min_w_0()
            .rounded(px(design::radius::CARD))
            .border_1()
            .border_color(cx.theme().border.opacity(design::hairline::SHELL))
            .child(
                h_flex()
                    .id(id)
                    .occlude()
                    .role(gpui::Role::Button)
                    .aria_label(title)
                    .aria_expanded(open)
                    .track_focus(&focus)
                    .tab_index(0)
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .rounded(px(design::radius::CARD))
                    .focus_visible(move |style| style.border_color(ring))
                    .active(|style| style.opacity(0.8))
                    .on_key_down(cx.listener(
                        move |this, event: &gpui::KeyDownEvent, window, cx| {
                            if keyboard_a11y::is_activation_key(&event.keystroke.key)
                                && !event.keystroke.modifiers.modified()
                            {
                                cx.stop_propagation();
                                this.dispatch(Command::ToggleSettingsFold(id), window, cx);
                            }
                        },
                    ))
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .hover(|style| style.bg(cx.theme().muted.opacity(0.55)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.dispatch(Command::ToggleSettingsFold(id), window, cx);
                        }),
                    )
                    .when_some(self.colorful_tint(title), |this, color| {
                        this.child(
                            div()
                                .flex_none()
                                .w(px(8.))
                                .h(px(8.))
                                .rounded_full()
                                .bg(color),
                        )
                    })
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(intro),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(cx.theme().muted_foreground)
                            .child(Icon::new(if open {
                                gpui_kit_assets::IconName::ChevronDown
                            } else {
                                gpui_kit_assets::IconName::ChevronRight
                            })),
                    ),
            )
            .when(open, |this| {
                this.child(
                    v_flex()
                        .min_w_0()
                        .ml_3()
                        .mr_3()
                        .mb_2()
                        .pl_3()
                        .border_l_1()
                        .border_color(cx.theme().border.opacity(design::hairline::SHELL))
                        .child(body),
                )
            })
            .into_any_element()
    }

    pub(super) fn settings_any_visible(&self, query: &str) -> bool {
        SETTINGS_SECTIONS
            .iter()
            .any(|(category, keywords)| self.settings_section_visible(*category, keywords, query))
    }

    /// Store/pack catalogs are built on first use instead of at
    /// startup: three catalog constructions (plus their string
    /// allocations) leave the cold-start path entirely.
    pub(super) fn ensure_catalogs(&mut self) {
        if self.theme_store.is_empty() {
            self.theme_store = eirvan_theme::store::builtin_catalog();
        }
        if self.plugin_store.is_empty() {
            self.plugin_store = eirvan_plugin::store::builtin_catalog();
        }
        if self.pack_catalog.is_empty() {
            self.pack_catalog = eirvan_document::desk::builtin_catalog();
        }
    }

    /// Human-readable error report: gated by the `human_errors`
    /// switch; when off, the raw text shows exactly as before.
    pub(super) fn report_error(&mut self, raw: String, cx: &mut Context<Self>) {
        if self.feature("human_errors", cx) {
            self.report(human_error(&raw), cx);
        } else {
            self.report(raw, cx);
        }
    }

    /// 3-second poll tick: auto-save pass. Only this window's tabs,
    /// only dirty documents with a path, through the normal save
    /// path (outside-change and encrypted-folder checks included).
    ///
    /// Deliberately does NOT check the `save_document` remote
    /// switch: saving is in the unified exemption table (manual
    /// Save/SaveAll bypass restriction, remote switches and the
    /// basic-only set), and auto-save is the same not-losing-work
    /// path — a remote switch must never silently stop drafts
    /// reaching disk. The `auto_save` switch and the user's own
    /// auto-save toggle below are the controls for this pass.
    pub(super) fn optimize_tick(&mut self, cx: &mut Context<Self>) {
        let settings = self.shared.settings();
        let dirty: Vec<usize> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| tab.session.is_dirty() && tab.session.path().is_some())
            .map(|(index, _)| index)
            .collect();
        let elapsed = self.last_autosave.map(|at| at.elapsed().as_secs());
        if !self.feature("auto_save", cx)
            || !auto_save_due(
                settings.auto_save_enabled,
                settings.clamped_auto_save_interval(),
                elapsed,
                dirty.len(),
            )
        {
            return;
        }
        self.last_autosave = Some(std::time::Instant::now());
        let mut saved = 0usize;
        self.quiet_save = true;
        for index in dirty {
            // A locked encrypted folder must not pop an error every
            // interval; skip it quietly, manual save still reports.
            if let Some(path) = self.tabs[index].session.path().map(Path::to_owned)
                && let Some(root) = self.encrypted_root_of(&path)
                && path != root
                && !self.shared.unlocked.borrow().contains_key(&root)
            {
                continue;
            }
            if self.save_tab_now(index, cx) {
                saved += 1;
            }
        }
        self.quiet_save = false;
        if saved > 0 {
            self.report(t("已自动保存"), cx);
        }
        cx.notify();
    }

    pub(super) fn toggle_auto_save(&mut self, cx: &mut Context<Self>) {
        let on = !self.shared.settings().auto_save_enabled;
        self.shared
            .update_settings(|settings| settings.auto_save_enabled = on);
        self.shared.notify_all(cx);
        cx.notify();
    }

    /// Cycles the auto-save interval through the offered steps.
    pub(super) fn cycle_auto_save_interval(&mut self, cx: &mut Context<Self>) {
        const STEPS: [u32; 5] = [10, 30, 60, 120, 300];
        let current = self.shared.settings().clamped_auto_save_interval();
        let next = STEPS
            .iter()
            .copied()
            .find(|step| *step > current)
            .unwrap_or(STEPS[0]);
        self.shared
            .update_settings(|settings| settings.auto_save_interval_secs = next);
        self.shared.notify_all(cx);
        cx.notify();
    }

    /// Accessibility switches: 0 reduce motion, 1 large text,
    /// 2 high contrast.
    pub(super) fn toggle_accessibility(
        &mut self,
        which: u8,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.shared.update_settings(|settings| match which {
            0 => settings.reduce_motion = !settings.reduce_motion,
            1 => settings.large_text = !settings.large_text,
            _ => settings.high_contrast = !settings.high_contrast,
        });
        if which == 1 {
            // Large text rides the editor font scale; re-apply so
            // open editors grow/shrink immediately.
            let settings = self.shared.settings();
            self.apply_typography(
                settings.clamped_editor_font_scale(),
                settings.clamped_editor_line_height(),
                cx,
            );
        }
        let _ = window;
        self.sync_motion_global(cx);
        self.shared.notify_all(cx);
        cx.notify();
    }

    pub(super) fn toggle_perf_panel(&mut self, cx: &mut Context<Self>) {
        let on = !self.shared.settings().perf_panel;
        self.shared
            .update_settings(|settings| settings.perf_panel = on);
        self.shared.notify_all(cx);
        cx.notify();
    }

    /// Drops every in-memory cache this window holds (directory
    /// listings, thumbnails, decoded images, note-name list,
    /// background decode). Everything rebuilds on demand.
    pub(super) fn clear_caches(&mut self, cx: &mut Context<Self>) {
        self.tree_cache.clear();
        self.md_thumb_cache.borrow_mut().clear();
        if let Ok(mut images) = self.image_cache.lock() {
            images.clear();
        }
        *self.bg_image_cache.borrow_mut() = None;
        self.wiki_names_cache = None;
        self.entry_bounds.borrow_mut().clear();
        self.fan_child_bounds.borrow_mut().clear();
        self.report(t("缓存已清理，需要时会自动重建"), cx);
        cx.notify();
    }

    pub(super) fn open_onboarding(&mut self, cx: &mut Context<Self>) {
        self.onboarding_step = Some(0);
        cx.notify();
    }

    pub(super) fn onboarding_next(&mut self, cx: &mut Context<Self>) {
        match self.onboarding_step {
            Some(step) if step + 1 < ONBOARDING_STEPS.len() => {
                self.onboarding_step = Some(step + 1);
            }
            _ => self.finish_onboarding(cx),
        }
        cx.notify();
    }

    pub(super) fn finish_onboarding(&mut self, cx: &mut Context<Self>) {
        self.onboarding_step = None;
        self.shared
            .update_settings(|settings| settings.onboarding_done = true);
        self.shared.notify_all(cx);
        cx.notify();
    }

    // ---- 设置页 rows ----

    pub(super) fn toggle_button(
        &self,
        id: &'static str,
        on: bool,
        command: Command,
        cx: &mut Context<Self>,
    ) -> Button {
        Button::new(id)
            .ghost()
            .small()
            .flex_none()
            .min_w(px(56.))
            .label(if on { t("开") } else { t("关") })
            .selected(on)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.dispatch(command.clone(), window, cx);
            }))
    }

    /// The one settings-row layout: title+description on the
    /// left, wrapping inside a flex_1 column (min 160px so a
    /// narrow drawer wraps the control below instead of
    /// squeezing text); the
    /// control sits in a fixed right-hand column (flex_none,
    /// min 96px, right-aligned so toggles line up). When the
    /// drawer is narrower than text+control, flex_wrap drops
    /// the control to its own line instead of squeezing the
    /// description or the button. Long descriptions wrap —
    /// they must never push the control off the row.
    pub(super) fn setting_row(
        &self,
        label: &'static str,
        hint: &'static str,
        control: Button,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        h_flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .py_1()
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(160.))
                    .child(div().text_sm().child(label))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(hint),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .min_w(px(96.))
                    .flex()
                    .justify_end()
                    .child(control.flex_none()),
            )
            .into_any_element()
    }

    pub(super) fn auto_save_settings_rows(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let settings = self.shared.settings();
        v_flex()
            .child(self.setting_row(
                t("自动保存"),
                t("有路径的文档改动后按间隔自动写入；未命名文档不会被擅自存成文件，文件被其他程序改过时也不会覆盖。"),
                self.toggle_button(
                    "auto-save-toggle",
                    settings.auto_save_enabled,
                    Command::ToggleAutoSave,
                    cx,
                ),
                cx,
            ))
            .child(self.setting_row(
                t("自动保存间隔"),
                t("下拉选择：10 秒 / 30 秒 / 1 分钟 / 2 分钟 / 5 分钟。"),
                Button::new("auto-save-interval")
                    .ghost()
                    .small()
                    .flex_none()
                    .label(format!(
                        "{} \u{25be}",
                        tf(
                            "{secs} 秒",
                            &[("secs", settings.clamped_auto_save_interval().to_string())],
                        )
                    ))
                    .on_click(cx.listener(
                        |this, event: &gpui::ClickEvent, window, cx| {
                            let position = event.position();
                            this.dispatch(
                                Command::GlassMenuAt(
                                    super::GlassMenuKind::SettingsChoice(2),
                                    position.x.as_f32(),
                                    position.y.as_f32() + 18.,
                                ),
                                window,
                                cx,
                            );
                        },
                    )),
                cx,
            ))
            .into_any_element()
    }

    pub(super) fn accessibility_settings_rows(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let settings = self.shared.settings();
        v_flex()
            .child(self.setting_row(
                t("动画效果"),
                t("面板弹性过渡、标签滑入、按钮反馈、滚动惯性、主题渐变、加载骨架、光标平滑、选中扩散、扇形影子与通知滑入。点右侧切换完整 / 减弱 / 关闭；减弱只保留短淡入淡出，关闭后界面直接到位。"),
                Button::new("animation-mode-cycle")
                    .ghost()
                    .small()
                    .flex_none()
                    .label(format!("{} \u{25be}", settings.animation_mode.label()))
                    .selected(settings.animation_mode.enabled())
                    .on_click(cx.listener(
                        |this, event: &gpui::ClickEvent, window, cx| {
                            let position = event.position();
                            this.dispatch(
                                Command::GlassMenuAt(
                                    super::GlassMenuKind::SettingsChoice(0),
                                    position.x.as_f32(),
                                    position.y.as_f32() + 18.,
                                ),
                                window,
                                cx,
                            );
                        },
                    )),
                cx,
            ))
            .child(self.setting_row(
                t("减少动效"),
                t("关掉删除粒子等装饰动画，界面更安静，也更省电。"),
                self.toggle_button(
                    "reduce-motion-toggle",
                    settings.reduce_motion,
                    Command::ToggleAccessibility(0),
                    cx,
                ),
                cx,
            ))
            .child(self.setting_row(
                t("大字模式"),
                t("编辑区、预览和阅读模式的字号整体放大四分之一。"),
                self.toggle_button(
                    "large-text-toggle",
                    settings.large_text,
                    Command::ToggleAccessibility(1),
                    cx,
                ),
                cx,
            ))
            .child(self.setting_row(
                t("高对比度"),
                t("设置页与性能面板的边框和文字对比更强，更容易看清。"),
                self.toggle_button(
                    "high-contrast-toggle",
                    settings.high_contrast,
                    Command::ToggleAccessibility(2),
                    cx,
                ),
                cx,
            ))
            .into_any_element()
    }

    pub(super) fn about_optimize_rows(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let settings = self.shared.settings();
        v_flex()
            .child(self.setting_row(
                t("性能面板"),
                t("在窗口右下角显示帧率、启动耗时和内存估算；关掉不占任何资源。"),
                self.toggle_button(
                    "perf-panel-toggle",
                    settings.perf_panel,
                    Command::TogglePerfPanel,
                    cx,
                ),
                cx,
            ))
            .child(
                self.setting_row(
                    t("清理缓存"),
                    t("清掉目录列表、缩略图和图片缓存释放内存，需要时会自动重建，不影响文档。"),
                    Button::new("clear-caches")
                        .ghost()
                        .small()
                        .flex_none()
                        .label(t("清理"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dispatch(Command::ClearCaches, window, cx);
                        })),
                    cx,
                ),
            )
            .child(
                self.setting_row(
                    t("首次引导"),
                    t("重新看一遍第一次打开时的分步介绍。"),
                    Button::new("replay-onboarding")
                        .ghost()
                        .small()
                        .flex_none()
                        .label(t("重看"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dispatch(Command::OpenOnboarding, window, cx);
                        })),
                    cx,
                ),
            )
            .into_any_element()
    }

    // ---- 性能面板 / 首次引导 overlays ----

    pub(super) fn perf_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.shared.settings().perf_panel || !self.feature("performance_panel", cx) {
            return None;
        }
        let document_bytes: usize = self
            .tabs
            .iter()
            .map(|tab| {
                tab.session
                    .blocks()
                    .iter()
                    .map(|b| b.text.len())
                    .sum::<usize>()
            })
            .sum();
        let tree_entries: usize = self.tree_cache.values().map(Vec::len).sum();
        let images = self
            .image_cache
            .lock()
            .map(|cache| cache.len())
            .unwrap_or(0);
        let memory = memory_estimate_bytes(
            document_bytes,
            tree_entries,
            self.md_thumb_cache.borrow().len(),
            images,
        );
        let line = |label: &'static str, value: String, cx: &mut Context<Self>| {
            h_flex()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(label),
                )
                .child(div().text_xs().child(value))
        };
        Some(
            v_flex()
                .absolute()
                .right(px(12.))
                .bottom(px(36.))
                .w(px(230.))
                .gap_1()
                .p_3()
                .rounded(px(design::radius::CARD))
                .border_1()
                .border_color(if self.shared.settings().high_contrast {
                    cx.theme().foreground
                } else {
                    cx.theme().border
                })
                .bg(cx.theme().popover)
                .text_color(cx.theme().popover_foreground)
                .shadow_md()
                .occlude()
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(t("性能面板")),
                )
                .child(line(
                    t("帧率"),
                    format!(
                        "{:.0} fps · {:.1} ms",
                        fps_from_frame_ms(self.perf_frame_ms),
                        self.perf_frame_ms
                    ),
                    cx,
                ))
                .child(line(
                    t("启动耗时"),
                    match self.first_frame_ms {
                        Some(ms) => tf("{ms} 毫秒", &[("ms", ms.to_string())]),
                        None => "—".to_owned(),
                    },
                    cx,
                ))
                .child(line(t("内存（估算）"), format_bytes(memory), cx))
                .child(line(
                    t("打开的文档"),
                    tf("{count} 篇", &[("count", self.tabs.len().to_string())]),
                    cx,
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(t("内存为应用自身占用估算，不含显卡驱动部分。")),
                )
                .into_any_element(),
        )
    }

    pub(super) fn onboarding_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let step = self.onboarding_step?;
        if !self.feature("onboarding", cx) {
            return None;
        }
        let (title, body) = ONBOARDING_STEPS[step.min(ONBOARDING_STEPS.len() - 1)];
        let last = step + 1 >= ONBOARDING_STEPS.len();
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui::black().opacity(0.35))
                .occlude()
                .child(
                    v_flex()
                        .w(px(440.))
                        .max_w(px((self.viewport_w - 32.).max(300.)))
                        .gap_3()
                        .p_5()
                        .rounded(px(design::radius::DIALOG))
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().popover)
                        .text_color(cx.theme().popover_foreground)
                        .shadow_lg()
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(tf(
                                    "第 {step} / {total} 步",
                                    &[
                                        ("step", (step + 1).to_string()),
                                        ("total", ONBOARDING_STEPS.len().to_string()),
                                    ],
                                )),
                        )
                        .child(
                            div()
                                .text_lg()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(t(title)),
                        )
                        .child(div().text_sm().child(t(body)))
                        .child(
                            h_flex()
                                .gap_2()
                                .justify_end()
                                .child(
                                    Button::new("onboarding-skip")
                                        .ghost()
                                        .small()
                                        .label(t("跳过"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.dispatch(Command::FinishOnboarding, window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("onboarding-next")
                                        .small()
                                        .label(if last {
                                            t("开始使用")
                                        } else {
                                            t("下一步")
                                        })
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.dispatch(Command::OnboardingNext, window, cx);
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}

/// First-run steps: (title, body), both i18n keys.
const ONBOARDING_STEPS: &[(&str, &str)] = &[
    (
        "欢迎使用 EIRVAN",
        "这是一个 Markdown 编辑器：左边是文档库，中间写文档，右边是时光机和批注。接下来用四步带你认一遍主要入口，随时可以跳过。",
    ),
    (
        "先选一个仓库文件夹",
        "仓库就是存放你文档的文件夹。点左上角打开仓库，或直接新建文档开始写；文档库里双击文件就能打开，右键有新建、重命名、合并等操作。",
    ),
    (
        "预览模式点一下就能改",
        "默认是预览模式：点任意段落直接编辑。状态栏可以切换源码/预览模式，源码模式右下角滑钮切换仅源码与源码+预览。改动会按设置里的间隔自动保存。",
    ),
    (
        "指南和设置都在手边",
        "左下角齿轮打开设置（按界面/编辑/文件等分类，顶部可搜索）；指南是一本可翻页的手册，每个功能都写了入口位置。工具搜索能搜到全部命令。",
    ),
];
