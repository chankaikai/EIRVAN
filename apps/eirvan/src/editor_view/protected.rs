//! Protected/export/docs tools: single-.van password, watermark
//! export, word-count chart and in-app plugin developer docs.
//! Menu, ribbon, right-click, shortcuts, settings and tool search
//! all funnel through `Command` dispatch, which checks the registry
//! switches (`van_password` / `export_watermark` /
//! `word_count_chart` / `plugin_dev_docs`); closing the panel and
//! unlocking an already-protected .van are exempt so a remote switch
//! can never lock the user out of their own document. Saving a
//! protected tab re-encrypts (see `save_tab_now`), never plaintext.

use super::*;
use eirvan_document::export::{Watermark, export_docx_with_watermark, export_pdf_themed};
use eirvan_document::productivity::{
    bar_fraction, chart_series, chart_summary, civil_from_days, format_date,
};

/// Which protected/export/docs panel is open (one at a time).
#[derive(Clone, PartialEq, Eq)]
pub(super) enum ProtectedPanel {
    /// Set/change the password of the current document (save-as
    /// protected .van when it is not already one).
    VanSet,
    /// Unlock a chosen protected .van file.
    VanOpen(PathBuf),
    /// Confirm removing the current .van password.
    VanRemove,
    Watermark,
    /// Word-count chart; payload is the window in days (7/14/30).
    WordChart(usize),
    PluginDocs,
}

impl EditorView {
    // ---- Single .van password ----

    fn clear_share_password_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for input in [&self.share_pw_input, &self.share_pw2_input] {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    pub(super) fn open_van_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_share_password_inputs(window, cx);
        self.protected_panel = Some(ProtectedPanel::VanSet);
        self.share_pw_input
            .clone()
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    pub(super) fn open_protected_van(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.choose_file(window, cx, |this, path, window, cx| {
            // Picking a plain file here just opens it normally;
            // only a protected .van needs the unlock dialog.
            let protected = eirvan_session::is_van(path)
                && std::fs::read(path)
                    .map(|bytes| eirvan_vault_crypto::van::is_password_van(&bytes))
                    .unwrap_or(false);
            if protected {
                this.open_van_unlock(path, window, cx);
            } else {
                this.open_path(path, window, cx);
            }
        });
    }

    /// Shows the unlock dialog for a protected .van (also reached
    /// from plain Open / file search / double-click via `open_path`).
    pub(super) fn open_van_unlock(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_share_password_inputs(window, cx);
        self.protected_panel = Some(ProtectedPanel::VanOpen(path.to_owned()));
        self.share_pw_input
            .clone()
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    pub(super) fn remove_van_password(&mut self, cx: &mut Context<Self>) {
        if self.tab().van_password.is_none() {
            self.report(t("当前文档没有 .van 密码"), cx);
            return;
        }
        self.protected_panel = Some(ProtectedPanel::VanRemove);
        cx.notify();
    }

    pub(super) fn confirm_van_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.protected_panel.clone() else {
            return;
        };
        let password = self.share_pw_input.read(cx).value().to_string();
        match panel {
            ProtectedPanel::VanOpen(path) => {
                let bytes = match std::fs::read(&path) {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        self.report(tf("读取失败：{error}", &[("error", error.to_string())]), cx);
                        return;
                    }
                };
                match eirvan_vault_crypto::van::decrypt_van(&bytes, &password) {
                    Ok(container) => {
                        match Session::open_from_bytes(&path, container) {
                            Ok(session) => {
                                self.protected_panel = None;
                                self.clear_share_password_inputs(window, cx);
                                self.push_tab(session, window, cx);
                                // The password lives only in this
                                // tab's memory so Save re-encrypts;
                                // it is never written to disk.
                                self.tab_mut().van_password = Some(password);
                                self.record_recent_edit(&path);
                                self.focus_active_editor(window, cx);
                                self.report(t("已打开带密码的 .van，保存仍会加密"), cx);
                            }
                            Err(error) => self.report(
                                tf("打开失败：{error}", &[("error", error.to_string())]),
                                cx,
                            ),
                        }
                    }
                    Err(error) => {
                        self.report(
                            tf(
                                "打不开：{error}（密码错误或文件已损坏）",
                                &[("error", error.to_string())],
                            ),
                            cx,
                        );
                    }
                }
            }
            ProtectedPanel::VanSet => {
                let confirm = self.share_pw2_input.read(cx).value().to_string();
                if password != confirm {
                    self.report(t("两次输入的密码不一致"), cx);
                    return;
                }
                if password.chars().count() < eirvan_vault_crypto::MIN_PASSWORD {
                    self.report(
                        tf(
                            "密码至少 {min} 位",
                            &[("min", eirvan_vault_crypto::MIN_PASSWORD.to_string())],
                        ),
                        cx,
                    );
                    return;
                }
                // Already a .van on disk: set/change in place.
                if let Some(path) = self.tab().session.path().map(Path::to_owned)
                    && eirvan_session::is_van(&path)
                {
                    self.protected_panel = None;
                    self.clear_share_password_inputs(window, cx);
                    self.tab_mut().van_password = Some(password);
                    if self.save_tab_now(self.active, cx) {
                        self.report(t("已给这个 .van 设置密码，保存仍会加密"), cx);
                    }
                    cx.notify();
                    return;
                }
                // Otherwise save-as a protected .van: render the
                // container, encrypt it, and adopt the new file as
                // this tab's home (like Save As).
                let directory = self
                    .tab()
                    .session
                    .path()
                    .and_then(|path| path.parent().map(|p| p.to_owned()))
                    .or_else(|| self.vault.clone())
                    .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
                    .unwrap_or_default();
                let name = self.document_name();
                let stem = name
                    .rsplit_once('.')
                    .map(|(stem, _)| stem.to_owned())
                    .unwrap_or(name);
                let chosen = cx.prompt_for_new_path(&directory, Some(&format!("{stem}.van")));
                self.protected_panel = None;
                self.clear_share_password_inputs(window, cx);
                cx.spawn_in(window, async move |this, cx| {
                    if let Ok(Ok(Some(mut path))) = chosen.await {
                        if path.extension().is_none_or(|e| e != "van") {
                            path.set_extension("van");
                        }
                        this.update_in(cx, |this, _, cx| {
                            let rendered = this.tab_mut().session.render_bytes(&path);
                            let result = rendered
                                .map_err(|error| error.to_string())
                                .and_then(|(container, saved)| {
                                    eirvan_vault_crypto::van::encrypt_van(&container, &password)
                                        .map(|bytes| (bytes, saved))
                                        .map_err(|error| error.to_string())
                                })
                                .and_then(|(bytes, saved)| {
                                    eirvan_session::write_atomic(&path, &bytes)
                                        .map(|()| (bytes, saved))
                                        .map_err(|error| error.to_string())
                                });
                            match result {
                                Ok((bytes, saved)) => {
                                    this.tab_mut().session.set_path(path.clone());
                                    this.tab_mut().session.mark_saved(bytes, saved);
                                    this.tab_mut().van_password = Some(password);
                                    this.report(
                                        tf(
                                            "已另存为带密码的 .van：{path}",
                                            &[("path", path.display().to_string())],
                                        ),
                                        cx,
                                    );
                                }
                                Err(error) => this.report(
                                    tf("设置 .van 密码失败：{error}", &[("error", error)]),
                                    cx,
                                ),
                            }
                            cx.notify();
                        })
                        .ok();
                    }
                })
                .detach();
            }
            ProtectedPanel::VanRemove => {
                self.protected_panel = None;
                let Some(path) = self.tab().session.path().map(Path::to_owned) else {
                    return;
                };
                // Write the plain container back, then forget the
                // password. Render first so a failure keeps the
                // protected file (and password) untouched.
                let rendered = self.tab_mut().session.render_bytes(&path);
                match rendered.and_then(|(container, saved)| {
                    eirvan_session::write_atomic(&path, &container)
                        .map(|()| (container, saved))
                        .map_err(eirvan_session::SessionError::Io)
                }) {
                    Ok((container, saved)) => {
                        self.tab_mut().session.mark_saved(container, saved);
                        self.tab_mut().van_password = None;
                        self.report(t("已移除这个 .van 的密码，文件恢复为普通 .van"), cx);
                    }
                    Err(error) => self.report(
                        tf("移除密码失败：{error}", &[("error", error.to_string())]),
                        cx,
                    ),
                }
            }
            _ => {}
        }
        cx.notify();
    }

    // ---- Watermark export ----

    pub(super) fn open_watermark_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let saved = self.shared.settings().export_watermark.clone();
        self.watermark_input.update(cx, |input, cx| {
            input.set_value(saved, window, cx);
            input.focus(window, cx);
        });
        self.protected_panel = Some(ProtectedPanel::Watermark);
        cx.notify();
    }

    pub(super) fn watermark_export(
        &mut self,
        pdf: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.watermark_input.read(cx).value().trim().to_owned();
        let Some(watermark) = Watermark::new(text.clone()).normalized() else {
            self.report(t("先输入水印文字"), cx);
            return;
        };
        self.shared.update_settings(|settings| {
            settings.export_watermark = text;
        });
        let title = self.document_name();
        let stem = title
            .rsplit_once('.')
            .map(|(stem, _)| stem.to_owned())
            .unwrap_or_else(|| title.clone());
        let body = self.tab().session.text();
        let pdf_theme = self.pdf_theme();
        let directory = self
            .tab()
            .session
            .path()
            .and_then(|path| path.parent().map(|p| p.to_owned()))
            .or_else(|| self.vault.clone())
            .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
            .unwrap_or_default();
        let ext = if pdf { "pdf" } else { "docx" };
        let chosen = cx.prompt_for_new_path(&directory, Some(&format!("{stem}.{ext}")));
        self.protected_panel = None;
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(mut path))) = chosen.await {
                if path.extension().is_none_or(|e| e != ext) {
                    path.set_extension(ext);
                }
                let result = if pdf {
                    Ok(export_pdf_themed(
                        &stem,
                        &body,
                        Some(&watermark),
                        &pdf_theme,
                    ))
                } else {
                    export_docx_with_watermark(&stem, &body, Some(&watermark))
                }
                .and_then(|bytes| std::fs::write(&path, bytes).map_err(|e| e.to_string()));
                this.update_in(cx, |this, _, cx| match result {
                    Ok(()) => this.report(
                        tf(
                            "已导出带水印文件到 {path}",
                            &[("path", path.display().to_string())],
                        ),
                        cx,
                    ),
                    Err(error) => this.report(tf("导出失败：{error}", &[("error", error)]), cx),
                })
                .ok();
            }
        })
        .detach();
        cx.notify();
    }

    // ---- Word-count chart / plugin docs ----

    pub(super) fn open_word_chart(&mut self, cx: &mut Context<Self>) {
        self.protected_panel = Some(ProtectedPanel::WordChart(14));
        cx.notify();
    }

    pub(super) fn open_plugin_docs(&mut self, cx: &mut Context<Self>) {
        self.protected_panel = Some(ProtectedPanel::PluginDocs);
        cx.notify();
    }

    pub(super) fn copy_plugin_example(&mut self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
            eirvan_plugin::docs::example_manifest_json(),
        ));
        self.report(t("示例插件清单已复制，粘贴保存为 plugin.json 即可改"), cx);
    }

    pub(super) fn export_plugin_docs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let directory = self
            .vault
            .clone()
            .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
            .unwrap_or_default();
        let chosen = cx.prompt_for_new_path(&directory, Some(t("EIRVAN插件开发说明.md")));
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(path))) = chosen.await {
                let result = std::fs::write(&path, eirvan_plugin::docs::plugin_docs_markdown());
                this.update_in(cx, |this, _, cx| match result {
                    Ok(()) => this.report(
                        tf(
                            "插件开发说明已导出到 {path}",
                            &[("path", path.display().to_string())],
                        ),
                        cx,
                    ),
                    Err(error) => {
                        this.report(tf("导出失败：{error}", &[("error", error.to_string())]), cx)
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    pub(super) fn close_protected(&mut self, cx: &mut Context<Self>) {
        self.protected_panel = None;
        cx.notify();
    }

    // ---- Overlay ----

    pub(super) fn protected_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let panel = self.protected_panel.as_ref()?;
        let close = Button::new("protected-close")
            .ghost()
            .small()
            .label(t("关闭"))
            .on_click(cx.listener(|this, _, window, cx| {
                this.dispatch(Command::CloseProtected, window, cx);
            }));
        let (title, body): (&str, gpui::AnyElement) = match panel {
            ProtectedPanel::VanSet => {
                let protected = self.tab().van_password.is_some();
                (
                    if protected {
                        t("修改 .van 密码")
                    } else {
                        t("给 .van 设置密码")
                    },
                    v_flex()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(t(
                                    "整个 .van（正文、附件、批注、版本）一起加密，密码至少 8 位、输两遍确认。密码忘了无法恢复，请自己保管。当前已是 .van 时原地设置/修改；还不是 .van 时另存为带密码的 .van。之后保存仍会加密，密码只存在本次运行的内存里。",
                                )),
                        )
                        .child(Input::new(&self.share_pw_input).cleanable(true))
                        .child(Input::new(&self.share_pw2_input).cleanable(true))
                        .child(
                            h_flex()
                                .gap_2()
                                .justify_end()
                                .when(protected, |this| {
                                    this.child(
                                        Button::new("van-remove")
                                            .ghost()
                                            .small()
                                            .label(t("移除密码…"))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.dispatch(
                                                    Command::RemoveVanPassword,
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                })
                                .child(close)
                                .child(
                                    Button::new("van-set-confirm")
                                        .primary()
                                        .small()
                                        .label(t("设置密码"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.dispatch(
                                                Command::ConfirmVanPassword,
                                                window,
                                                cx,
                                            );
                                        })),
                                ),
                        )
                        .into_any_element(),
                )
            }
            ProtectedPanel::VanOpen(path) => (
                t("打开带密码的 .van"),
                v_flex()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(tf(
                                "输入密码打开 {path}。打开后保存仍会加密，密码只存在本次运行的内存里。",
                                &[("path", path.display().to_string())],
                            )),
                    )
                    .child(Input::new(&self.share_pw_input).cleanable(true))
                    .child(
                        h_flex()
                            .gap_2()
                            .justify_end()
                            .child(close)
                            .child(
                                Button::new("van-open-confirm")
                                    .primary()
                                    .small()
                                    .label(t("打开"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.dispatch(
                                            Command::ConfirmVanPassword,
                                            window,
                                            cx,
                                        );
                                    })),
                            ),
                    )
                    .into_any_element(),
            ),
            ProtectedPanel::VanRemove => (
                t("移除 .van 密码"),
                v_flex()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(t(
                                "移除后这个文件恢复为普通 .van，谁拿到文件都能打开正文、附件、批注和版本。确定移除吗？",
                            )),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .justify_end()
                            .child(close)
                            .child(
                                Button::new("van-remove-confirm")
                                    .primary()
                                    .small()
                                    .label(t("确定移除"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.dispatch(
                                            Command::ConfirmVanPassword,
                                            window,
                                            cx,
                                        );
                                    })),
                            ),
                    )
                    .into_any_element(),
            ),
            ProtectedPanel::Watermark => (
                t("水印导出"),
                v_flex()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(t(
                                "输入水印文字（如「内部资料」），导出 PDF 或 Word 时每页斜排半透明水印。水印文字会记住，下次打开自动填好；原文档不受影响。",
                            )),
                    )
                    .child(Input::new(&self.watermark_input).cleanable(true))
                    .child(
                        h_flex()
                            .gap_2()
                            .justify_end()
                            .child(close)
                            .child(
                                Button::new("watermark-docx")
                                    .small()
                                    .label(t("导出 Word…"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.dispatch(
                                            Command::WatermarkExportDocx,
                                            window,
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                Button::new("watermark-pdf")
                                    .primary()
                                    .small()
                                    .label(t("导出 PDF…"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.dispatch(
                                            Command::WatermarkExportPdf,
                                            window,
                                            cx,
                                        );
                                    })),
                            ),
                    )
                    .into_any_element(),
            ),
            ProtectedPanel::WordChart(days) => {
                let days = *days;
                let stats = self.shared.writing_stats.borrow().clone();
                let series = chart_series(&stats, self.today(), days);
                let summary = chart_summary(&series);
                let max_words = summary.best_words;
                let bars = h_flex()
                    .items_end()
                    .gap_1()
                    .h(px(150.))
                    .children(series.iter().enumerate().map(|(index, day)| {
                        let height = 6.0 + bar_fraction(day.words, max_words) * 118.0;
                        let (_, month, date) = civil_from_days(day.day);
                        let is_today = index + 1 == series.len();
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(if day.words > 0 {
                                        day.words.to_string()
                                    } else {
                                        String::new()
                                    }),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .max_w(px(34.))
                                    .h(px(height))
                                    .rounded_t_md()
                                    .bg(if is_today {
                                        cx.theme().primary
                                    } else {
                                        cx.theme().primary.opacity(0.45)
                                    }),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!("{month}/{date}")),
                            )
                    }));
                let doc = self.tab().document_stats();
                let best = summary
                    .best_day
                    .map(format_date)
                    .unwrap_or_else(|| t("暂无").to_owned());
                (
                    t("字数统计图表"),
                    v_flex()
                        .gap_2()
                        .child(
                            h_flex().gap_1().children([7usize, 14, 30].into_iter().map(
                                |range| {
                                    Button::new(("word-chart-range", range))
                                        .small()
                                        .selected(days == range)
                                        .label(tf(
                                            "近 {days} 天",
                                            &[("days", range.to_string())],
                                        ))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.dispatch(
                                                Command::WordChartRange(range),
                                                window,
                                                cx,
                                            );
                                        }))
                                },
                            )),
                        )
                        .child(bars)
                        .child(div().text_sm().child(tf(
                            "共 {total} 字 · 日均 {daily} 字 · 写作日均 {active} 字 · 写作 {days} 天 · 最佳 {best}（{best_words} 字）",
                            &[
                                ("total", summary.total.to_string()),
                                ("daily", summary.daily_average.to_string()),
                                ("active", summary.active_average.to_string()),
                                ("days", summary.active_days.to_string()),
                                ("best", best),
                                ("best_words", summary.best_words.to_string()),
                            ],
                        )))
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(tf(
                                    "当前文档：共 {chars} 字（中文 {cjk}，英文词 {words}），{lines} 行，{paragraphs} 段，{headings} 个标题。柱状图统计的是每天新写的字数（删除不扣减），只存在本机。",
                                    &[
                                        ("chars", doc.chars.to_string()),
                                        ("cjk", doc.cjk_chars.to_string()),
                                        ("words", doc.latin_words.to_string()),
                                        ("lines", doc.lines.to_string()),
                                        ("paragraphs", doc.paragraphs.to_string()),
                                        ("headings", doc.headings.to_string()),
                                    ],
                                )),
                        )
                        .child(h_flex().justify_end().child(close))
                        .into_any_element(),
                )
            }
            ProtectedPanel::PluginDocs => (
                t("插件开发文档"),
                v_flex()
                    .gap_2()
                    .child(
                        div()
                            .id("plugin-docs-scroll")
                            .max_h(px(420.))
                            .overflow_y_scroll()
                            .child(v_flex().gap_3().children(
                                eirvan_plugin::docs::DOC_SECTIONS
                                    .iter()
                                    .map(|(heading, text)| {
                                        v_flex()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .child(t(heading)),
                                            )
                                            .child(div().text_sm().child(t(text)))
                                    }),
                            )),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .justify_end()
                            .child(close)
                            .child(
                                Button::new("plugin-docs-export")
                                    .small()
                                    .label(t("导出开发说明…"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.dispatch(
                                            Command::ExportPluginDocs,
                                            window,
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                Button::new("plugin-docs-copy")
                                    .primary()
                                    .small()
                                    .label(t("复制示例清单"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.dispatch(
                                            Command::CopyPluginExample,
                                            window,
                                            cx,
                                        );
                                    })),
                            ),
                    )
                    .into_any_element(),
            ),
        };
        Some(self.dialog_overlay(title, body, cx))
    }
}
