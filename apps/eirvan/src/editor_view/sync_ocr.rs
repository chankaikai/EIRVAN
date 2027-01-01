//! WebDAV sync + image OCR UI.
//!
//! Every entry (settings page, menu「工具」/「插入」, ribbon,
//! right-click glass menu, shortcuts, tool search) funnels
//! through `Command` dispatch, which checks the `webdav_sync` /
//! `image_ocr` registry switches. The engines themselves live in
//! `eirvan-sync` / `eirvan-ocr` (no GPUI, unit-tested, including
//! an in-memory WebDAV server round-trip).
//!
//! Boundaries stated in the guide and settings text: the WebDAV
//! password is session-memory only (never in settings.json, so
//! never in a user-data export); deletions do not propagate;
//! `.eirvan/` metadata does not sync; OCR has no built-in engine
//! in this build (Windows.Media.Ocr needs unsafe WinRT, which
//! the workspace forbids) — it runs a local command the user
//! configured or an explicitly enabled engine pack, and without
//! one it says so and offers manual paste.

use super::*;

/// OCR dialog state: the chosen image, the tab it inserts into,
/// and the status line (engine result / no-engine explanation).
pub(super) struct OcrDialog {
    image: PathBuf,
    tab_id: u64,
    note: String,
}

impl EditorView {
    // ---- WebDAV settings ----

    fn webdav_config_from_inputs(&self, cx: &App) -> eirvan_sync::WebDavConfig {
        let password = self.webdav_password_input.read(cx).value().to_string();
        let password = if password.is_empty() {
            self.shared.webdav_password.borrow().clone()
        } else {
            password
        };
        eirvan_sync::WebDavConfig {
            server: self.webdav_server_input.read(cx).value().trim().to_owned(),
            username: self.webdav_user_input.read(cx).value().trim().to_owned(),
            password,
        }
    }

    /// Persists server + username; the password goes to shared
    /// session memory only. Returns the config for immediate use.
    pub(super) fn save_webdav_settings(
        &mut self,
        cx: &mut Context<Self>,
    ) -> eirvan_sync::WebDavConfig {
        let config = self.webdav_config_from_inputs(cx);
        *self.shared.webdav_password.borrow_mut() = config.password.clone();
        self.shared.update_settings(|settings| {
            settings.webdav_server = config.server.clone();
            settings.webdav_username = config.username.clone();
        });
        config
    }

    pub(super) fn webdav_test(&mut self, cx: &mut Context<Self>) {
        let config = self.save_webdav_settings(cx);
        if let Err(error) = config.base_url() {
            self.report(error.to_string(), cx);
            return;
        }
        self.report(t("正在测试 WebDAV 连接…"), cx);
        let work = cx.background_spawn(async move { eirvan_sync::test_connection(&config) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(()) => this.report(t("WebDAV 连接正常，账号密码可用"), cx),
                    Err(error) => this.report(error.to_string(), cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn webdav_sync(
        &mut self,
        mode: eirvan_sync::SyncMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.shared.sync_running.get() {
            self.report(t("WebDAV 正在同步中，等它完成再点"), cx);
            return;
        }
        let Some(vault) = self.vault.clone() else {
            self.report(t("还没有打开仓库文件夹，先打开仓库再同步"), cx);
            return;
        };
        // Never sync under unsaved edits: upload would push the
        // old disk version, download would overwrite the disk
        // under a dirty editor that later saves over it.
        let dirty_in_vault = self.tabs.iter().any(|tab| {
            tab.session.is_dirty()
                && tab
                    .session
                    .path()
                    .is_some_and(|path| path.starts_with(&vault))
        });
        if dirty_in_vault {
            self.report(
                t("仓库里有未保存的文档，先保存（Ctrl+S）再同步，免得同步到旧版本"),
                cx,
            );
            return;
        }
        let settings = self.shared.settings();
        let mut config = eirvan_sync::WebDavConfig {
            server: settings.webdav_server.clone(),
            username: settings.webdav_username.clone(),
            password: self.shared.webdav_password.borrow().clone(),
        };
        // From the settings page the inputs are the freshest copy.
        if self.settings_open {
            config = self.save_webdav_settings(cx);
        }
        if config.server.trim().is_empty() || config.username.trim().is_empty() {
            self.open_settings_drawer(window, cx);
            self.report(t("先在设置「WebDAV 同步」里填服务器地址和账号密码"), cx);
            cx.notify();
            return;
        }
        if let Err(error) = config.base_url() {
            self.open_settings_drawer(window, cx);
            self.report(error.to_string(), cx);
            cx.notify();
            return;
        }
        let state_file = eirvan_settings::user_data_dir()
            .join("sync")
            .join(eirvan_sync::state_file_name(&config.server, &vault));
        self.shared.sync_running.set(true);
        self.report(
            tf(
                "正在{mode}仓库…（文件多时要等一会，界面可继续用）",
                &[("mode", mode.label().to_owned())],
            ),
            cx,
        );
        let work = cx.background_spawn(async move {
            eirvan_sync::sync_vault(&vault, &config, mode, &state_file)
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.shared.sync_running.set(false);
                match result {
                    Ok(report) => {
                        let summary = report.summary(mode);
                        this.shared.update_settings(|settings| {
                            settings.webdav_last_sync = summary.clone();
                        });
                        this.refresh_tree(cx);
                        this.report(summary, cx);
                    }
                    Err(error) => this.report(error.to_string(), cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn webdav_settings_section(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let settings = self.shared.settings();
        let running = self.shared.sync_running.get();
        let mut section = v_flex()
            .gap_1()
            .child(div().text_xs().text_color(cx.theme().muted_foreground).child(t(
                "把当前仓库文件夹和 WebDAV 服务器（Nextcloud、NAS、坚果云等）上的文件夹同步：上传、下载或双向。两边都改过的文件保留双份，冲突副本放在原文件旁边并在同步结果里列出。删除不会传播（删掉的文件会从另一边同步回来，要删请两边都删）；.eirvan 元数据（颜色标记等）不同步；加密文件夹按密文原样同步。密码只保存在本次运行的内存里，不写入设置文件，重启后要重新输入；http:// 地址密码在网络上可被读到，建议用 https://。",
            )))
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_none().w(px(72.)).text_sm().child(t("服务器地址")))
                    .child(div().flex_1().min_w_0().child(Input::new(&self.webdav_server_input).cleanable(true).small())),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_none().w(px(72.)).text_sm().child(t("账号")))
                    .child(div().flex_1().min_w_0().child(Input::new(&self.webdav_user_input).cleanable(true).small())),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_none().w(px(72.)).text_sm().child(t("密码")))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
.child(Input::new(&self.webdav_password_input).cleanable(true).small()),
                    ),
            )
            .child(
                h_flex()
                    .gap_1()
                    .flex_wrap()
                    .child(
                        Button::new("webdav-save")
                            .ghost()
                            .small()
                            .flex_none()
                            .label(t("保存同步设置"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::SaveWebDavSettings, window, cx);
                            })),
                    )
                    .child(
                        Button::new("webdav-test")
                            .ghost()
                            .small()
                            .flex_none()
                            .label(t("测试连接"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::WebDavTest, window, cx);
                            })),
                    )
                    .child(
                        Button::new("webdav-upload")
                            .small()
                            .flex_none()
                            .label(t("上传"))
                            .disabled(running)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(
                                    Command::WebDavSync(eirvan_sync::SyncMode::Upload),
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        Button::new("webdav-download")
                            .small()
                            .flex_none()
                            .label(t("下载"))
                            .disabled(running)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(
                                    Command::WebDavSync(eirvan_sync::SyncMode::Download),
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        Button::new("webdav-twoway")
                            .primary()
                            .small()
                            .flex_none()
                            .icon(gpui_kit_assets::IconName::CloudSync)
                            .label(if running {
                                t("同步中…")
                            } else {
                                t("双向同步")
                            })
                            .disabled(running)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(
                                    Command::WebDavSync(eirvan_sync::SyncMode::TwoWay),
                                    window,
                                    cx,
                                );
                            })),
                    ),
            );
        if !settings.webdav_last_sync.is_empty() {
            section = section.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(tf(
                        "上次同步：{summary}",
                        &[("summary", settings.webdav_last_sync.clone())],
                    )),
            );
        }
        section.into_any_element()
    }

    // ---- Image OCR ----

    pub(super) fn save_ocr_command(&mut self, cx: &mut Context<Self>) {
        let template = self.ocr_command_input.read(cx).value().trim().to_owned();
        if !template.is_empty()
            && let Err(error) = eirvan_ocr::validate_template(&template)
        {
            self.report(error.to_string(), cx);
            return;
        }
        self.shared.update_settings(|settings| {
            settings.ocr_command = template.clone();
        });
        self.report(
            if template.is_empty() {
                t("已清除 OCR 命令：现在没有识别引擎，识别时会提供手动粘贴")
            } else {
                t("OCR 命令已保存，点「图片 OCR」选图片试试")
            },
            cx,
        );
        cx.notify();
    }

    pub(super) fn enable_ocr_pack(
        &mut self,
        pack_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (packs, _) =
            eirvan_ocr::discover_packs(&eirvan_ocr::packs_dir(&eirvan_settings::user_data_dir()));
        let Some(pack) = packs.iter().find(|pack| pack.id == pack_id) else {
            self.report(t("这个 OCR 资源包找不到了，检查 ocr-packs 文件夹"), cx);
            return;
        };
        let template = pack.command_template.clone();
        let name = pack.name.clone();
        self.shared.update_settings(|settings| {
            settings.ocr_command = template.clone();
        });
        self.ocr_command_input.update(cx, |input, cx| {
            input.set_value(template, window, cx);
        });
        self.report(
            tf(
                "已启用 OCR 资源包「{name}」，点「图片 OCR」选图片试试",
                &[("name", name)],
            ),
            cx,
        );
        cx.notify();
    }

    pub(super) fn ocr_settings_section(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let settings = self.shared.settings();
        let (packs, problems) =
            eirvan_ocr::discover_packs(&eirvan_ocr::packs_dir(&eirvan_settings::user_data_dir()));
        let engine_note = if settings.ocr_command.trim().is_empty() {
            t(
                "还没有识别引擎：点「图片 OCR」会说明，并可手动粘贴文字。装好本地 OCR（如 Tesseract）后把命令填在下面即可；也可以把 OCR 资源包放进用户数据 ocr-packs 文件夹，在这里启用。识别全在本机，不上传图片。",
            )
        } else {
            t(
                "当前引擎是下面这条本地命令（{image} 会换成图片路径，程序输出就是识别文字）。识别全在本机，不上传图片。清空并保存即停用引擎。",
            )
        };
        let mut section = v_flex()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(engine_note),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.ocr_command_input).cleanable(true).small()))
                    .child(
                        Button::new("ocr-save-command")
                            .small()
                            .flex_none()
                            .label(t("保存 OCR 命令"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::SaveOcrEngine, window, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t(
                        "示例（Tesseract 中文+英文）：\"C:\\Program Files\\Tesseract-OCR\\tesseract.exe\" {image} stdout -l chi_sim+eng",
                    )),
            );
        for (pack_index, pack) in packs.iter().enumerate() {
            let pack_id = pack.id.clone();
            let label = if pack.version.is_empty() {
                pack.name.clone()
            } else {
                format!("{} {}", pack.name, pack.version)
            };
            section = section.child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(220.))
                            .child(div().text_sm().child(label))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(pack.description.clone()),
                            ),
                    )
                    .child(
                        Button::new(("ocr-pack-enable", pack_index))
                            .ghost()
                            .small()
                            .flex_none()
                            .label(t("启用此资源包"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.dispatch(Command::EnableOcrPack(pack_id.clone()), window, cx);
                            })),
                    ),
            );
        }
        for problem in &problems {
            section = section.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(tf(
                        "OCR 资源包有问题：{problem}",
                        &[("problem", problem.clone())],
                    )),
            );
        }
        section.into_any_element()
    }

    pub(super) fn start_ocr(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab_id = self.tab().id;
        self.choose_file(window, cx, move |this, path, window, cx| {
            this.ocr_image(tab_id, path.to_owned(), window, cx);
        });
    }

    fn ocr_image(
        &mut self,
        tab_id: u64,
        image: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Sniff by content, not extension; cap the size handed
        // to an external engine.
        let head = std::fs::File::open(&image).and_then(|mut file| {
            use std::io::Read as _;
            let mut buffer = [0u8; 16];
            let read = file.read(&mut buffer)?;
            Ok(buffer[..read].to_vec())
        });
        match head {
            Ok(bytes) if eirvan_ocr::image_extension(&bytes).is_some() => {}
            _ => {
                self.report(
                    t("选的不是图片文件（按内容判断，要 PNG/JPG/GIF/BMP/WebP/TIFF）"),
                    cx,
                );
                return;
            }
        }
        if std::fs::metadata(&image).is_ok_and(|m| m.len() > 64 * 1024 * 1024) {
            self.report(t("图片超过 64 MiB，先压缩或裁剪再识别"), cx);
            return;
        }
        let template = self.shared.settings().ocr_command;
        if template.trim().is_empty() {
            self.open_ocr_dialog(
                tab_id,
                image,
                t("还没有识别引擎（设置「图片 OCR」里填本地 OCR 命令或启用资源包）。先手动把文字打/粘贴到下面，插入方式一样。")
                    .to_owned(),
                "",
                window,
                cx,
            );
            return;
        }
        self.report(t("正在识别图片文字…"), cx);
        let engine = eirvan_ocr::ExternalCommandEngine { template };
        let engine_name = eirvan_ocr::OcrEngine::name(&engine);
        let image_for_work = image.clone();
        let work = cx.background_spawn(async move {
            eirvan_ocr::OcrEngine::recognize(&engine, &image_for_work)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| match result {
                Ok(text) => {
                    let note = tf(
                        "已用本地引擎 {engine} 识别，检查修改后插入。",
                        &[("engine", engine_name)],
                    );
                    this.open_ocr_dialog(tab_id, image, note, &text, window, cx);
                }
                Err(error) => {
                    let note = tf(
                        "{error}。可以手动把文字打/粘贴到下面插入。",
                        &[("error", error.to_string())],
                    );
                    this.open_ocr_dialog(tab_id, image, note, "", window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn open_ocr_dialog(
        &mut self,
        tab_id: u64,
        image: PathBuf,
        note: String,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ocr_text_input.update(cx, |input, cx| {
            input.set_value(text, window, cx);
            input.focus(window, cx);
        });
        self.ocr_dialog = Some(OcrDialog {
            image,
            tab_id,
            note,
        });
        cx.notify();
    }

    /// Inserts the dialog text (and optionally the image itself
    /// as an attachment above it) into the originating tab.
    pub(super) fn ocr_insert(
        &mut self,
        with_image: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self.ocr_dialog.take() else {
            return;
        };
        let text = self.ocr_text_input.read(cx).value().trim().to_owned();
        if text.is_empty() && !with_image {
            self.report(t("文字是空的，没有插入"), cx);
            cx.notify();
            return;
        }
        let Some(index) = self.tab_index(dialog.tab_id) else {
            self.report(t("原来的标签页已关闭，没有插入"), cx);
            cx.notify();
            return;
        };
        let mut insertion = String::new();
        if with_image {
            match self.tabs[index].session.add_asset(&dialog.image) {
                Ok(markdown) => {
                    insertion.push_str(&markdown);
                    if !text.is_empty() {
                        insertion.push_str("\n\n");
                    }
                }
                Err(error) => {
                    self.report(
                        tf("插入图片失败：{error}", &[("error", error.to_string())]),
                        cx,
                    );
                    cx.notify();
                    return;
                }
            }
        }
        insertion.push_str(&text);
        let editor = self.tabs[index].editor.clone();
        editor.update(cx, |editor, cx| editor.insert(insertion, window, cx));
        self.report(
            if with_image {
                t("已插入图片和文字，请保存为 .van 以便一起打包")
            } else {
                t("已插入识别文字")
            },
            cx,
        );
        cx.notify();
    }

    pub(super) fn ocr_copy(&mut self, cx: &mut Context<Self>) {
        let text = self.ocr_text_input.read(cx).value().trim().to_owned();
        if text.is_empty() {
            self.report(t("文字是空的，没有复制"), cx);
            return;
        }
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        self.report(t("识别文字已复制"), cx);
    }

    pub(super) fn ocr_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let dialog = self.ocr_dialog.as_ref()?;
        let image_name = dialog
            .image
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_start()
                .justify_center()
                .pt(px(90.))
                .bg(gpui::black().opacity(0.35))
                .child(
                    v_flex()
                        .w(px((self.viewport_w - 32.).clamp(300., 560.)))
                        .gap_3()
                        .p_4()
                        .rounded(px(design::radius::DIALOG))
                        .border_1()
                        .border_color(cx.theme().border.opacity(design::hairline::SHELL))
                        .bg(cx.theme().popover)
                        .shadow_lg()
                        .text_color(cx.theme().popover_foreground)
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(
                                        |this, event: &gpui::MouseDownEvent, window, cx| {
                                            this.dispatch(
                                                Command::DialogDragBegin(
                                                    "ocr",
                                                    event.position.x.as_f32(),
                                                    event.position.y.as_f32(),
                                                ),
                                                window,
                                                cx,
                                            );
                                        },
                                    ),
                                )
                                .child(
                                    gpui_component::Icon::new(gpui_kit_assets::IconName::ScanText)
                                        .small(),
                                )
                                .child(
                                    div()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .child(t("图片 OCR")),
                                )
                                .child(div().flex_1())
                                .child(div().text_xs().child(image_name)),
                        )
                        .child(div().text_sm().child(dialog.note.clone()))
                        .child(Textarea::new(&self.ocr_text_input))
                        .child(
                            h_flex()
                                .gap_2()
                                .justify_end()
                                .flex_wrap()
                                .child(
                                    Button::new("ocr-cancel")
                                        .ghost()
                                        .small()
                                        .label(t("取消"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.dispatch(Command::CancelOcr, window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("ocr-copy")
                                        .ghost()
                                        .small()
                                        .label(t("复制文字"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.dispatch(Command::OcrCopyText, window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("ocr-insert-image")
                                        .small()
                                        .label(t("插入图片和文字"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.dispatch(
                                                Command::OcrInsertImageAndText,
                                                window,
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    Button::new("ocr-insert")
                                        .primary()
                                        .small()
                                        .label(t("插入文字"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.dispatch(Command::OcrInsertText, window, cx);
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}
