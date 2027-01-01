//! Settings extras backed by the publisher service: diagnostics
//! upload + FAQ search under「用户反馈」, and the「商店投稿」
//! section. Every button dispatches a `Command`, so the remote
//! `feedback` / `store_submit` switches gate all entry points at
//! the dispatch layer. Diagnostics carry version, system and the
//! recent crash log only — sanitized and truncated in
//! `eirvan_update::upload_diagnostics`, never document content,
//! tokens or activation codes.

use super::*;

impl EditorView {
    fn service_endpoint(&self, cx: &App) -> Option<String> {
        self.shared.online.read(cx).server_endpoint()
    }

    /// Uploads one diagnostics bundle. The log is the newest
    /// crash record (or a plain "no crash" line); version and
    /// system ride along so the publisher can reproduce.
    pub(super) fn do_upload_diagnostics(&mut self, cx: &mut Context<Self>) {
        if self.diagnostics_busy {
            return;
        }
        let Some(endpoint) = self.service_endpoint(cx) else {
            self.report(t("服务器未配置，诊断包无法上传"), cx);
            return;
        };
        let (device, version) = {
            let online = self.shared.online.read(cx);
            (online.device_code().to_owned(), online.version())
        };
        let log = eirvan_settings::crash::latest_crash_text(
            &eirvan_settings::user_data_dir(),
            eirvan_update::DIAGNOSTICS_LOG_LIMIT,
        )
        .unwrap_or_else(|| t("（暂无崩溃日志，用户主动上传诊断包）").to_owned());
        let system = eirvan_update::os_description();
        self.diagnostics_busy = true;
        self.report(t("正在上传诊断包…"), cx);
        cx.notify();
        let work = cx.background_spawn(async move {
            eirvan_update::upload_diagnostics(&endpoint, &device, &version, &system, &log)
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.diagnostics_busy = false;
                match result {
                    Ok(()) => this.report(t("诊断包已上传，谢谢"), cx),
                    Err(error) => this.report(
                        tf("诊断包上传失败：{error}", &[("error", error.message)]),
                        cx,
                    ),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Searches the publisher FAQ with the settings input.
    pub(super) fn do_search_faq(&mut self, cx: &mut Context<Self>) {
        let query = self.faq_input.read(cx).value().trim().to_owned();
        let Some(endpoint) = self.service_endpoint(cx) else {
            self.faq_note = t("服务器未配置，常见问题暂时查不了").to_owned();
            cx.notify();
            return;
        };
        self.faq_note = t("正在查询…").to_owned();
        cx.notify();
        let work = cx.background_spawn(async move { eirvan_update::fetch_faq(&endpoint, &query) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(faqs) => {
                        this.faq_note = if faqs.is_empty() {
                            t("没有匹配的常见问题，换个关键词，或直接在上面发反馈").to_owned()
                        } else {
                            String::new()
                        };
                        this.faq_results = faqs;
                    }
                    Err(error) => {
                        this.faq_results.clear();
                        this.faq_note = tf("查询失败：{error}", &[("error", error.message)]);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// FAQ search + diagnostics upload + feedback suggestions,
    /// under the feedback box in settings.
    pub(super) fn feedback_extras_rows(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let suggestions = self.shared.online.read(cx).feedback_suggestions().to_vec();
        let mut rows = v_flex().gap_2().pt_2();
        if !suggestions.is_empty() {
            rows = rows.child(
                div()
                    .text_sm()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(t("这些常见问题可能正好能帮到你")),
            );
            for faq in &suggestions {
                rows = rows.child(faq_row(faq, cx));
            }
        }
        rows = rows
            .child(
                div()
                    .text_sm()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(t("常见问题")),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.faq_input).cleanable(true)),
                    )
                    .child(
                        Button::new("faq-search")
                            .small()
                            .flex_none()
                            .label(t("搜索"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::SearchFaq, window, cx);
                            })),
                    ),
            );
        if !self.faq_note.is_empty() {
            rows = rows.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.faq_note.clone()),
            );
        }
        for faq in &self.faq_results {
            rows = rows.child(faq_row(faq, cx));
        }
        rows = rows
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(
                        "遇到问题可以上传诊断包：只含版本号、系统信息和最近的崩溃日志（自动脱敏、截断到 256 KB），不含文档内容、账号令牌和激活码。",
                    )),
            )
            .child(
                h_flex().child(
                    Button::new("upload-diagnostics")
                        .small()
                        .ghost()
                        .flex_none()
                        .label(if self.diagnostics_busy {
                            t("正在上传…")
                        } else {
                            t("上传诊断包")
                        })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dispatch(Command::UploadDiagnostics, window, cx);
                        })),
                ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(
                        "发布者给的签名黑名单文件（eirvan-blacklist.json）可以手动导入：离线时也按名单判定封禁，签名不对的文件会被拒绝。",
                    )),
            )
            .child(
                h_flex().child(
                    Button::new("import-blacklist")
                        .small()
                        .ghost()
                        .flex_none()
                        .label(t("导入黑名单文件"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dispatch(Command::ImportBlacklist, window, cx);
                        })),
                ),
            );
        rows.into_any_element()
    }

    /// Picks a publisher-signed blacklist export and imports it
    /// into the online center (signature + pinned-key check
    /// there). A ban naming this device takes effect at once.
    pub(super) fn do_import_blacklist(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t("选择发布者导出的签名黑名单文件").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = chosen.await
                && let Some(path) = paths.first()
            {
                let path = path.clone();
                this.update_in(cx, |this, _, cx| {
                    let message = match std::fs::read_to_string(&path) {
                        Ok(text) => {
                            let mut result = Err(String::new());
                            this.shared.online.update(cx, |online, _cx| {
                                result = online.import_blacklist_export(&text);
                            });
                            match result {
                                Ok(count) => tf(
                                    "黑名单已导入：共 {count} 条，离线时也按这份名单判定",
                                    &[("count", count.to_string())],
                                ),
                                Err(error) => error,
                            }
                        }
                        Err(error) => {
                            tf("读黑名单文件失败：{error}", &[("error", error.to_string())])
                        }
                    };
                    this.report(message, cx);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// Picks a file as the store submission payload.
    pub(super) fn do_choose_store_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t("选择要投稿的主题/插件文件（上限 512 KB）").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = chosen.await
                && let Some(path) = paths.first()
            {
                let path = path.clone();
                this.update_in(cx, |this, _, cx| {
                    match std::fs::read(&path) {
                        Ok(bytes) if bytes.len() > eirvan_update::STORE_PAYLOAD_LIMIT => {
                            this.store_submit_note = tf(
                                "文件 {size} KB，超过投稿上限 512 KB，精简后再投",
                                &[("size", bytes.len().div_ceil(1024).to_string())],
                            );
                        }
                        Ok(bytes) => {
                            let name = path
                                .file_name()
                                .map(|name| name.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            this.store_submit_note = tf(
                                "已选文件：{name}（{size} KB），点下面按钮投稿",
                                &[
                                    ("name", name.clone()),
                                    ("size", bytes.len().div_ceil(1024).to_string()),
                                ],
                            );
                            this.store_file = Some((name, bytes));
                        }
                        Err(error) => {
                            this.store_submit_note =
                                tf("读文件失败：{error}", &[("error", error.to_string())]);
                        }
                    }
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// Submits the pasted/chosen payload as a theme or plugin.
    /// Needs a logged-in account (the server takes the session
    /// token); oversize payloads are refused before sending.
    pub(super) fn do_submit_store(&mut self, kind: &'static str, cx: &mut Context<Self>) {
        if self.store_busy {
            return;
        }
        let name = self.store_name_input.read(cx).value().trim().to_owned();
        let description = self.store_desc_input.read(cx).value().trim().to_owned();
        let version = self.store_version_input.read(cx).value().trim().to_owned();
        if name.is_empty() || version.is_empty() {
            self.store_submit_note = t("投稿要填名称和版本号").to_owned();
            cx.notify();
            return;
        }
        let payload = match &self.store_file {
            Some((_, bytes)) => bytes.clone(),
            None => self
                .store_payload_input
                .read(cx)
                .value()
                .as_bytes()
                .to_vec(),
        };
        if payload.is_empty() {
            self.store_submit_note = t("先粘贴投稿内容，或点「选文件」选一个文件").to_owned();
            cx.notify();
            return;
        }
        if payload.len() > eirvan_update::STORE_PAYLOAD_LIMIT {
            self.store_submit_note = tf(
                "投稿内容 {size} KB，超过上限 512 KB，精简后再投",
                &[("size", payload.len().div_ceil(1024).to_string())],
            );
            cx.notify();
            return;
        }
        let (endpoint, token) = {
            let online = self.shared.online.read(cx);
            (online.server_endpoint(), online.account_token().to_owned())
        };
        if token.is_empty() {
            self.store_submit_note =
                t("投稿需要先登录账号：设置「激活」下方「账号」区登录后再来").to_owned();
            cx.notify();
            return;
        }
        let Some(endpoint) = endpoint else {
            self.store_submit_note = t("服务器未配置，投稿暂时不可用").to_owned();
            cx.notify();
            return;
        };
        self.store_busy = true;
        self.store_submit_note = t("正在投稿…").to_owned();
        cx.notify();
        let work = cx.background_spawn(async move {
            eirvan_update::submit_store_item(
                &endpoint,
                &token,
                kind,
                &name,
                &description,
                &version,
                &payload,
            )
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.store_busy = false;
                match result {
                    Ok(()) => {
                        this.store_submit_note =
                            t("投稿已提交审核，通过后会出现在商店里").to_owned();
                        this.report(t("投稿已提交审核"), cx);
                    }
                    Err(error) => {
                        this.store_submit_note =
                            tf("投稿失败：{error}", &[("error", error.message)]);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The「商店投稿」section in settings.
    pub(super) fn store_submit_rows(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let logged_in = !self.shared.online.read(cx).account_email().is_empty();
        let mut rows = v_flex()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(if logged_in {
                        t("把自己做的主题或插件投到审核队列：填名称、介绍、版本号，粘贴内容或选文件（上限 512 KB），点对应按钮投稿。通过审核后会出现在主题/插件商店里。")
                    } else {
                        t("投稿需要先登录账号（设置「激活」下方「账号」区）。填好名称、介绍、版本号，粘贴内容或选文件（上限 512 KB），登录后点对应按钮投稿。")
                    }),
            )
            .child(Input::new(&self.store_name_input).cleanable(true))
            .child(Input::new(&self.store_desc_input).cleanable(true))
            .child(Input::new(&self.store_version_input).cleanable(true))
            .child(Textarea::new(&self.store_payload_input))
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        Button::new("store-choose-file")
                            .small()
                            .ghost()
                            .label(t("选文件"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::ChooseStoreFile, window, cx);
                            })),
                    )
                    .child(
                        Button::new("store-submit-theme")
                            .small()
                            .label(t("投稿主题"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::SubmitStoreTheme, window, cx);
                            })),
                    )
                    .child(
                        Button::new("store-submit-plugin")
                            .small()
                            .label(t("投稿插件"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::SubmitStorePlugin, window, cx);
                            })),
                    ),
            );
        if let Some((name, bytes)) = &self.store_file {
            rows = rows.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(tf(
                        "投稿内容来自文件：{name}（{size} KB）；粘贴框内容会被忽略",
                        &[
                            ("name", name.clone()),
                            ("size", bytes.len().div_ceil(1024).to_string()),
                        ],
                    )),
            );
        }
        if !self.store_submit_note.is_empty() {
            rows = rows.child(div().text_sm().child(self.store_submit_note.clone()));
        }
        rows.into_any_element()
    }
}

/// One FAQ question/answer pair.
fn faq_row(faq: &eirvan_update::Faq, cx: &App) -> gpui::AnyElement {
    v_flex()
        .gap_1()
        .child(
            div()
                .text_sm()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(faq.question.clone()),
        )
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(faq.answer.clone()),
        )
        .into_any_element()
}
