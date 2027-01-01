//! System integration （系统集成） settings: `.md` / `.van` file
//! association, Explorer "用 EIRVAN 打开" context menu,
//! auto-start on login, and desktop / Start-menu shortcuts.
//!
//! The registry layout itself lives in
//! `eirvan_settings::install` as pure plans; this module only
//! turns the settings「关于」toggles and tool-search entries into
//! plan applications. Every entry point funnels through
//! `Command` dispatch, so the `system_integration` registry
//! switch gates them all. The installer script registers the
//! same keys through `--register-integration` (see `main.rs`),
//! and the toggle state shown here is read back from the
//! machine, so script-installed and settings-installed state
//! agree.

use super::*;
use eirvan_settings::install::{self, IntegrationState};

impl EditorView {
    /// Re-reads integration state from the registry / shortcut
    /// files and mirrors it into settings, so the toggles show
    /// the truth after an installer-script run. Called when the
    /// settings page opens and after every toggle; never in
    /// render (registry queries do not belong in a frame).
    pub(super) fn refresh_integration_state(&mut self, cx: &mut Context<Self>) {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let state = install::query_state(&exe);
        self.integration_state = Some(state);
        let settings = self.shared.settings();
        if settings.integration_file_association != state.file_association
            || settings.integration_context_menu != state.context_menu
            || settings.integration_auto_start != state.auto_start
            || settings.integration_shortcuts != state.shortcuts
        {
            self.shared.update_settings(|settings| {
                settings.integration_file_association = state.file_association;
                settings.integration_context_menu = state.context_menu;
                settings.integration_auto_start = state.auto_start;
                settings.integration_shortcuts = state.shortcuts;
            });
        }
        cx.notify();
    }

    /// State for rendering: the last machine read when available,
    /// else the remembered settings choices.
    fn integration_state(&self) -> IntegrationState {
        if let Some(state) = self.integration_state {
            return state;
        }
        let settings = self.shared.settings();
        IntegrationState {
            file_association: settings.integration_file_association,
            context_menu: settings.integration_context_menu,
            auto_start: settings.integration_auto_start,
            shortcuts: settings.integration_shortcuts,
        }
    }

    /// One toggle flip: apply the plan for the new state, then
    /// re-read the machine so a partial failure shows as-is
    /// instead of the toggle claiming success.
    fn toggle_integration(&mut self, which: u8, cx: &mut Context<Self>) {
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(error) => {
                self.report(
                    tf("系统集成失败：{error}", &[("error", error.to_string())]),
                    cx,
                );
                return;
            }
        };
        let state = self.integration_state();
        let (name, on, result) = match which {
            0 => {
                let on = !state.file_association;
                (
                    t("文件关联（.md / .van）"),
                    on,
                    install::apply_plan(&install::association_plan(&exe, on)),
                )
            }
            1 => {
                let on = !state.context_menu;
                (
                    t("资源管理器右键菜单"),
                    on,
                    install::apply_plan(&install::context_menu_plan(&exe, on)),
                )
            }
            2 => {
                let on = !state.auto_start;
                (
                    t("开机启动"),
                    on,
                    install::apply_plan(&install::auto_start_plan(&exe, on)),
                )
            }
            _ => {
                let on = !state.shortcuts;
                (
                    t("桌面与开始菜单快捷方式"),
                    on,
                    install::apply_shortcuts(&exe, on),
                )
            }
        };
        match result {
            Ok(()) => {
                self.report(
                    if on {
                        tf("已开启：{name}", &[("name", name.to_owned())])
                    } else {
                        tf("已关闭：{name}", &[("name", name.to_owned())])
                    },
                    cx,
                );
            }
            Err(error) => {
                self.report(
                    tf("系统集成失败：{error}", &[("error", error.to_string())]),
                    cx,
                );
            }
        }
        self.refresh_integration_state(cx);
        self.shared.notify_all(cx);
    }

    pub(super) fn toggle_file_association(&mut self, cx: &mut Context<Self>) {
        self.toggle_integration(0, cx);
    }

    pub(super) fn toggle_context_menu_integration(&mut self, cx: &mut Context<Self>) {
        self.toggle_integration(1, cx);
    }

    pub(super) fn toggle_auto_start(&mut self, cx: &mut Context<Self>) {
        self.toggle_integration(2, cx);
    }

    pub(super) fn toggle_shortcuts(&mut self, cx: &mut Context<Self>) {
        self.toggle_integration(3, cx);
    }

    /// Settings「关于」→「系统集成」rows.
    pub(super) fn system_integration_settings_rows(
        &self,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let state = self.integration_state();
        v_flex()
            .child(self.setting_row(
                t("文件关联（.md / .van）"),
                t("双击 .md 或 .van 文件用 EIRVAN 打开；若双击仍打开别的软件，去 Windows 设置「默认应用」里选 EIRVAN（已登记在列表里）。"),
                self.toggle_button(
                    "integration-file-association",
                    state.file_association,
                    Command::ToggleFileAssociation,
                    cx,
                ),
                cx,
            ))
            .child(self.setting_row(
                t("资源管理器右键菜单"),
                t("在文件、文件夹或文件夹空白处右键，多一项「用 EIRVAN 打开」；右键文件夹会把该文件夹作为仓库打开。"),
                self.toggle_button(
                    "integration-context-menu",
                    state.context_menu,
                    Command::ToggleContextMenu,
                    cx,
                ),
                cx,
            ))
            .child(self.setting_row(
                t("开机启动"),
                t("登录 Windows 后自动打开 EIRVAN。"),
                self.toggle_button(
                    "integration-auto-start",
                    state.auto_start,
                    Command::ToggleAutoStart,
                    cx,
                ),
                cx,
            ))
            .child(self.setting_row(
                t("桌面与开始菜单快捷方式"),
                t("桌面一个、开始菜单 EIRVAN 文件夹里一个（附卸载入口）；关掉会删掉这些快捷方式。"),
                self.toggle_button(
                    "integration-shortcuts",
                    state.shortcuts,
                    Command::ToggleShortcuts,
                    cx,
                ),
                cx,
            ))
            .into_any_element()
    }
}
