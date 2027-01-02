//! Declarative plugin host: settings section, plugin panel page,
//! ribbon/tool-search contributions and command execution.
//!
//! Plugins never run code here. A plugin command maps to one of the
//! closed `eirvan_plugin::Action` variants, executed by the host only
//! after dispatch checked the remote `plugin` feature switch, the
//! plugin is enabled, and every permission the action needs was
//! granted by the user item by item. Documents inside an encrypted
//! folder are off-limits to plugins entirely (anti-leak rule).

use super::*;
use eirvan_plugin::{Action, Permission, Plugin};

impl EditorView {
    fn plugin_by_id(&self, id: &str) -> Option<Plugin> {
        self.shared
            .plugins
            .borrow()
            .iter()
            .find(|plugin| plugin.manifest.id == id)
            .cloned()
    }

    fn save_plugin_state(&mut self, cx: &mut Context<Self>) {
        let result = {
            let plugins = self.shared.plugins.borrow();
            eirvan_plugin::save_state(&eirvan_plugin::plugins_dir(), &plugins)
        };
        if let Err(error) = result {
            self.report(error.to_string(), cx);
        }
    }

    pub(super) fn plugin_toggle(&mut self, id: &str, cx: &mut Context<Self>) {
        {
            let mut plugins = self.shared.plugins.borrow_mut();
            if let Some(plugin) = plugins.iter_mut().find(|p| p.manifest.id == id) {
                plugin.state.enabled = !plugin.state.enabled;
            }
        }
        self.save_plugin_state(cx);
        self.shared.notify_all(cx);
        cx.notify();
    }

    pub(super) fn plugin_grant(
        &mut self,
        id: &str,
        permission: Permission,
        cx: &mut Context<Self>,
    ) {
        {
            let mut plugins = self.shared.plugins.borrow_mut();
            if let Some(plugin) = plugins.iter_mut().find(|p| p.manifest.id == id)
                && !plugin.state.granted.remove(&permission)
            {
                plugin.state.granted.insert(permission);
            }
        }
        self.save_plugin_state(cx);
        self.shared.notify_all(cx);
        cx.notify();
    }

    pub(super) fn plugin_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t("导入插件包（.zip 或 plugin.json）").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = chosen.await
                && let Some(path) = paths.first()
            {
                this.update_in(cx, |this, _, cx| {
                    match eirvan_plugin::import_package(&eirvan_plugin::plugins_dir(), path) {
                        Ok(plugin) => {
                            let name = plugin.manifest.name.clone();
                            this.shared.plugins.borrow_mut().push(plugin);
                            this.report(
                                tf(
                                    "插件「{name}」已导入，默认禁用，请在设置里启用并授权",
                                    &[("name", name)],
                                ),
                                cx,
                            );
                        }
                        Err(error) => this.report(error.to_string(), cx),
                    }
                    this.shared.notify_all(cx);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    pub(super) fn plugin_install_example(&mut self, cx: &mut Context<Self>) {
        match eirvan_plugin::install_example(&eirvan_plugin::plugins_dir()) {
            Ok(plugin) => {
                self.shared.plugins.borrow_mut().push(plugin);
                self.report(t("示例插件已安装，请启用并逐项授权"), cx);
            }
            Err(error) => self.report(error.to_string(), cx),
        }
        self.shared.notify_all(cx);
        cx.notify();
    }

    pub(super) fn plugin_open_panel(
        &mut self,
        plugin_id: &str,
        panel_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(plugin) = self.plugin_by_id(plugin_id) else {
            return;
        };
        if !plugin.panel_allowed() {
            self.report(t("插件未启用或未授予面板权限"), cx);
            return;
        }
        if !plugin
            .manifest
            .contributes
            .panels
            .iter()
            .any(|panel| panel.id == panel_id)
        {
            return;
        }
        self.leave_settings(cx);
        if !self.guide_floating {
            self.guide_open = false;
        }
        self.plugin_panel = Some((plugin_id.to_owned(), panel_id.to_owned()));
        // Plugin pages are their own dock panel (movable like
        // every feature); dock off falls back to the document
        // panel overlay.
        if self.dock_enabled(cx) {
            self.open_panel(PanelKind::Plugin, window, cx);
        } else {
            self.reveal_document_panel(window, cx);
        }
        cx.notify();
    }

    /// Executes one declarative plugin command. Called only from
    /// dispatch, which already checked the remote `plugin` switch.
    pub(super) fn plugin_command(
        &mut self,
        plugin_id: &str,
        command_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(plugin) = self.plugin_by_id(plugin_id) else {
            return;
        };
        let Some(command) = plugin
            .manifest
            .contributes
            .commands
            .iter()
            .find(|command| command.id == command_id)
            .cloned()
        else {
            return;
        };
        if !plugin.command_allowed(&command) {
            self.report(t("插件未启用或权限未授予，请在设置「插件」里授权"), cx);
            return;
        }
        // Anti-leak: plugins never touch documents inside an
        // encrypted folder, even while it is unlocked.
        if let Some(path) = self.tab().session.path()
            && self.encrypted_root_of(path).is_some()
        {
            self.report(t("加密文件夹里的文档不向插件开放"), cx);
            return;
        }
        if self.tab().van_password.is_some() {
            self.report(t("带密码的 .van 不向插件开放"), cx);
            return;
        }
        let title = self.tab().name();
        let text = self.tab().session.text();
        match &command.action {
            Action::WordCount => {
                let chars = text.chars().count();
                let words = text.split_whitespace().count();
                let lines = text.lines().count();
                self.report(
                    tf(
                        "字数统计：{chars} 字符 · {words} 词 · {lines} 行",
                        &[
                            ("chars", chars.to_string()),
                            ("words", words.to_string()),
                            ("lines", lines.to_string()),
                        ],
                    ),
                    cx,
                );
            }
            Action::InsertTemplate { text: template } => {
                let rendered = template
                    .replace("{{title}}", &title)
                    .replace("{{date}}", &today_label());
                self.apply_plugin_text(format!("{text}{rendered}"), window, cx);
                self.report(t("插件已插入内容"), cx);
            }
            Action::ReplaceAll { find, replace } => {
                let count = text.matches(find.as_str()).count();
                if count == 0 {
                    self.report(t("没有找到要替换的内容"), cx);
                    return;
                }
                self.apply_plugin_text(text.replace(find.as_str(), replace), window, cx);
                self.report(
                    tf("插件已替换 {count} 处", &[("count", count.to_string())]),
                    cx,
                );
            }
            Action::ExportText {
                extension,
                template,
            } => {
                let rendered = template
                    .replace("{{title}}", &title)
                    .replace("{{content}}", &text);
                let directory = self
                    .tab()
                    .session
                    .path()
                    .and_then(|path| path.parent().map(Path::to_path_buf))
                    .unwrap_or_else(|| PathBuf::from("."));
                let stem = title
                    .rsplit_once('.')
                    .map(|(stem, _)| stem)
                    .unwrap_or(&title)
                    .to_owned();
                let chosen =
                    cx.prompt_for_new_path(&directory, Some(&format!("{stem}.{extension}")));
                cx.spawn_in(window, async move |this, cx| {
                    if let Ok(Ok(Some(path))) = chosen.await {
                        this.update_in(cx, |this, _, cx| match std::fs::write(&path, &rendered) {
                            Ok(()) => this.report(t("插件导出完成"), cx),
                            Err(error) => this.report(
                                tf("插件导出失败：{error}", &[("error", error.to_string())]),
                                cx,
                            ),
                        })
                        .ok();
                    }
                })
                .detach();
            }
        }
        cx.notify();
    }

    fn apply_plugin_text(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab().session.text() != text {
            self.doc_snapshot(true, cx);
        }
        self.tab_mut().session.set_text(&text);
        let editor = self.tab().editor.clone();
        editor.update(cx, |editor, cx| editor.set_value(text, window, cx));
    }

    /// Enabled plugin commands for tool search: (label, keywords, command).
    pub(super) fn plugin_tool_entries(&self) -> Vec<(String, String, Command)> {
        let mut entries = Vec::new();
        for plugin in self.shared.plugins.borrow().iter() {
            if !plugin.state.enabled {
                continue;
            }
            for command in &plugin.manifest.contributes.commands {
                entries.push((
                    format!("{} · {}", plugin.manifest.name, command.title),
                    format!("plugin 插件 {}", command.keywords),
                    Command::RunPlugin(plugin.manifest.id.clone(), command.id.clone()),
                ));
            }
            for panel in &plugin.manifest.contributes.panels {
                entries.push((
                    format!("{} · {}", plugin.manifest.name, panel.title),
                    "plugin panel 插件 面板".to_owned(),
                    Command::OpenPluginPanel(plugin.manifest.id.clone(), panel.id.clone()),
                ));
            }
        }
        entries
    }

    /// Ribbon group with enabled plugin commands (视图 tab), or None.
    pub(super) fn ribbon_plugin_group(
        &self,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let mut buttons = Vec::new();
        for (index, plugin) in self.shared.plugins.borrow().iter().enumerate() {
            if !plugin.state.enabled {
                continue;
            }
            for command in &plugin.manifest.contributes.commands {
                let plugin_id = plugin.manifest.id.clone();
                let command_id = command.id.clone();
                let label = command.title.clone();
                let button = Button::new(("ribbon-plugin", index * 64 + buttons.len()))
                    .ghost()
                    .h(px(52.))
                    .min_w(px(58.))
                    .px_1()
                    .tooltip(label.clone())
                    .accessibility_label(label.clone())
                    .child(self.stacked_content(label, gpui_kit_assets::IconName::Puzzle));
                buttons.push(button.on_click(cx.listener(move |this, _, window, cx| {
                    this.dispatch(
                        Command::RunPlugin(plugin_id.clone(), command_id.clone()),
                        window,
                        cx,
                    );
                })));
                if buttons.len() >= 6 {
                    break;
                }
            }
        }
        if buttons.is_empty() {
            None
        } else {
            Some(
                self.ribbon_group(t("插件"), compact, buttons, cx)
                    .into_any_element(),
            )
        }
    }

    /// Settings page 「插件」 section: list, enable/disable, per-item
    /// permission grants, import, install example.
    pub(super) fn plugin_settings_section(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let plugins = self.shared.plugins.borrow().clone();
        let mut section = v_flex().gap_1().child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(t(
                    "插件是纯数据声明，不执行代码；每项权限都要你逐项授予。插件目录在用户数据目录 plugins/ 下。",
                )),
        );
        if plugins.is_empty() {
            section = section.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t("还没有插件。可以安装示例插件，或导入插件包。")),
            );
        }
        for (plugin_index, plugin) in plugins.iter().enumerate() {
            let id = plugin.manifest.id.clone();
            let enabled = plugin.state.enabled;
            let mut card = v_flex()
                .gap_1()
                .p_2()
                .rounded(px(design::radius::CARD))
                .border_1()
                .border_color(cx.theme().border.opacity(design::hairline::SHELL))
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(gpui_component::Icon::new(gpui_kit_assets::IconName::Puzzle).small())
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w(px(220.))
                                .child(div().text_sm().child(format!(
                                    "{} v{}",
                                    plugin.manifest.name, plugin.manifest.version
                                )))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(plugin.manifest.description.clone()),
                                ),
                        )
                        .child(
                            Button::new(("plugin-toggle", plugin_index))
                                .ghost()
                                .small()
                                .flex_none()
                                .label(if enabled {
                                    t("已启用")
                                } else {
                                    t("已禁用")
                                })
                                .selected(enabled)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.dispatch(Command::TogglePlugin(id.clone()), window, cx);
                                })),
                        ),
                );
            for (permission_index, permission) in plugin.manifest.permissions.iter().enumerate() {
                let granted = plugin.state.granted.contains(permission);
                let plugin_id = plugin.manifest.id.clone();
                let permission = *permission;
                card = card.child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().text_xs().child(t(permission.label())))
                        .child(
                            Button::new(("plugin-grant", plugin_index * 16 + permission_index))
                                .ghost()
                                .xsmall()
                                .flex_none()
                                .label(if granted {
                                    t("已授予")
                                } else {
                                    t("未授予")
                                })
                                .selected(granted)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.dispatch(
                                        Command::GrantPlugin(plugin_id.clone(), permission),
                                        window,
                                        cx,
                                    );
                                })),
                        ),
                );
            }
            for (panel_index, panel) in plugin.manifest.contributes.panels.iter().enumerate() {
                let plugin_id = plugin.manifest.id.clone();
                let panel_id = panel.id.clone();
                card = card.child(
                    Button::new(("plugin-panel-open", plugin_index * 16 + panel_index))
                        .ghost()
                        .small()
                        .flex_none()
                        .icon(gpui_kit_assets::IconName::PanelRight)
                        .label(panel.title.clone())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.dispatch(
                                Command::OpenPluginPanel(plugin_id.clone(), panel_id.clone()),
                                window,
                                cx,
                            );
                        })),
                );
            }
            section = section.child(card);
        }
        section.child(
            h_flex()
                .flex_wrap()
                .gap_2()
                .child(
                    Button::new("plugin-import")
                        .small()
                        .flex_none()
                        .icon(gpui_kit_assets::IconName::Download)
                        .label(t("导入插件包"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dispatch(Command::ImportPlugin, window, cx);
                        })),
                )
                .child(
                    Button::new("plugin-dev-docs")
                        .small()
                        .flex_none()
                        .icon(gpui_kit_assets::IconName::BookOpenText)
                        .label(t("插件开发文档"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dispatch(Command::OpenPluginDocs, window, cx);
                        })),
                )
                .child(
                    Button::new("plugin-example")
                        .small()
                        .flex_none()
                        .icon(gpui_kit_assets::IconName::Puzzle)
                        .label(t("安装示例插件"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dispatch(Command::InstallExamplePlugin, window, cx);
                        })),
                ),
        )
    }

    /// Declarative plugin panel page (document area).
    pub(super) fn plugin_panel_page(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (plugin_id, panel_id) = self.plugin_panel.clone().unwrap_or_default();
        let plugin = self.plugin_by_id(&plugin_id);
        let panel = plugin.as_ref().and_then(|plugin| {
            plugin
                .manifest
                .contributes
                .panels
                .iter()
                .find(|panel| panel.id == panel_id)
                .cloned()
        });
        let mut page = v_flex().size_full().gap_2().p_4().child(
            h_flex()
                .items_center()
                .gap_2()
                .child(
                    Button::new("plugin-panel-back")
                        .ghost()
                        .small()
                        .icon(gpui_kit_assets::IconName::ArrowLeft)
                        .label(t("返回"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.plugin_panel = None;
                            if this.dock_enabled(cx) {
                                this.close_panel(PanelKind::Plugin, window, cx);
                            }
                            this.restore_surface_after_overlay(window, cx);
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .text_lg()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(panel.as_ref().map(|p| p.title.clone()).unwrap_or_default()),
                ),
        );
        if let (Some(plugin), Some(panel)) = (plugin.filter(|plugin| plugin.state.enabled), panel) {
            for line in &panel.lines {
                page = page.child(div().text_sm().child(line.clone()));
            }
            for (command_index, command) in plugin.manifest.contributes.commands.iter().enumerate()
            {
                let plugin_id = plugin.manifest.id.clone();
                let command_id = command.id.clone();
                page = page.child(
                    Button::new(("plugin-panel-command", command_index))
                        .small()
                        .icon(gpui_kit_assets::IconName::Puzzle)
                        .label(command.title.clone())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.dispatch(
                                Command::RunPlugin(plugin_id.clone(), command_id.clone()),
                                window,
                                cx,
                            );
                        })),
                );
            }
        } else {
            page = page.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t("插件面板不可用（插件已禁用或被移除）")),
            );
        }
        page
    }
}

fn today_label() -> String {
    // No date crate in the workspace; derive from the Unix epoch.
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| (d.as_secs() / 86_400) as i64)
        .unwrap_or(0);
    // Civil-from-days (Howard Hinnant's algorithm), UTC.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}
