//! Writing tools: AI continue/polish (user's own API key in local
//! settings, OpenAI-compatible endpoint), template library,
//! full-text search with highlighted hits (current / all
//! documents), recent edits, favorites, split compare, and
//! touchpad gestures. Pure logic lives in
//! `eirvan_document::writing`; every entry point funnels through
//! `Command` dispatch so the registry switches (`ai_writing` /
//! `template_library` / `full_text_search` / `recent_edits` /
//! `favorites` / `split_compare` / `touchpad_gestures`) gate menu,
//! ribbon, right-click, shortcuts and tool search alike. Closing
//! an overlay is exempt in dispatch so a remote switch can never
//! trap the user.
//!
//! Boundaries stated in the guide: the API key is typed by the
//! user, stored only in the local settings file, stripped from
//! user-data exports, and sent only to the endpoint the user
//! typed; AI context is bounded (tail before cursor / selection);
//! templates are plain Markdown (`{{title}}`/`{{date}}` filled),
//! user templates live in the vault's `.eirvan/templates/`;
//! encrypted folders never enter full-text search or compare;
//! pinch zoom is what Windows reports as Ctrl+wheel.

use super::*;
use eirvan_document::writing::{
    AI_PROVIDERS, AiMode, AiSendScope, BUILTIN_TEMPLATES, DiffKind, DiffRow, GestureAction,
    RecentEdit, SearchMatch, ai_endpoint_url, ai_error_human, ai_key_required, ai_parse_response,
    ai_parse_stream_line, ai_prompt_with, ai_provider, ai_request_body_ex, clamp_ai_context_chars,
    clamp_ai_temperature, clamp_ai_timeout_secs, classify_gesture, diff_lines, find_matches,
    push_recent, render_template, zoomed_font_scale,
};
use std::io::{BufRead as _, BufReader, Read as _};

pub(super) struct AiState {
    pub(super) polish: bool,
    pub(super) running: bool,
    pub(super) note: String,
}

pub(super) struct TemplateState {
    /// (title, category, body, is_user) — built-ins first, then the
    /// vault's `.eirvan/templates/*.md`.
    pub(super) items: Vec<(String, String, String, bool)>,
    pub(super) note: String,
}

pub(super) struct FullHit {
    /// None = the current document (jump selects in place).
    pub(super) path: Option<PathBuf>,
    pub(super) label: String,
    pub(super) matches: Vec<SearchMatch>,
}

pub(super) struct FullSearchState {
    pub(super) all_docs: bool,
    pub(super) hits: Vec<FullHit>,
    pub(super) note: String,
}

pub(super) struct SplitState {
    pub(super) other_label: String,
    pub(super) rows: Vec<DiffRow>,
    pub(super) candidates: Vec<(PathBuf, String)>,
    pub(super) note: String,
    pub(super) swapped: bool,
}

/// One AI request's parameters (generate + test connection).
pub(super) struct AiCall {
    pub(super) url: String,
    pub(super) model: String,
    pub(super) key: String,
    pub(super) system: String,
    pub(super) user: String,
    pub(super) temperature: f32,
    pub(super) stream: bool,
    pub(super) timeout_secs: u64,
    pub(super) progress: Option<std::sync::mpsc::Sender<String>>,
    /// Backend `human_errors` switch: off = raw errors only.
    pub(super) human_errors: bool,
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Overlay shell shared by the writing panels: same glass card as
/// the tags/calendar overlays, occluded so clicks never fall
/// through to the document behind.
pub(super) fn writing_shell(
    view: &EditorView,
    id: &'static str,
    width: f32,
    cx: &mut Context<EditorView>,
) -> gpui::Div {
    // 面板弹性过渡： every overlay panel sharing this shell
    // rises in with a slight overshoot (motion.rs panel_pose);
    // reduced/off land immediately.
    // Colourful accents: the shell render already synced the
    // setting+remote gate into dialog_chrome; do not overwrite
    // it with the setting alone here.
    // One floating-shell treatment for every tool panel
    // (design.rs): panel radius, hairline border, opaque
    // frosted surface, one soft shadow. 16px padding, 12px
    // group gap — content groups read as groups.
    let shell = design::floating_shell(
        v_flex()
            .absolute()
            .top(px(64.))
            .right(px(16.))
            .w(px(width.min((view.viewport_w - 32.).max(300.))))
            .max_h(px((view.viewport_h - 110.).max(280.)))
            .gap_3()
            .p_4()
            .overflow_hidden(),
        false,
        cx,
    );
    let _ = (view, id);
    shell
}

pub(super) fn panel_header(
    id: &'static str,
    title: &'static str,
    icon: gpui_kit_assets::IconName,
    close: Command,
    cx: &mut Context<EditorView>,
) -> gpui::Div {
    let drag_key = super::dialog_chrome::dialog_key_for_close(&close);
    h_flex()
        .items_center()
        .gap_2()
        .min_w_0()
        .pb_2()
        .border_b_1()
        .border_color(cx.theme().border.opacity(design::hairline::DIVIDER))
        // Title bar drags the whole dialog (unified chrome);
        // the close button stops propagation via its own click.
        .when_some(drag_key, |this, key| {
            this.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    this.dispatch(
                        Command::DialogDragBegin(
                            key,
                            event.position.x.as_f32(),
                            event.position.y.as_f32(),
                        ),
                        window,
                        cx,
                    );
                }),
            )
        })
        .child(design::header_chip(
            icon,
            super::dialog_chrome::colorful_tint(title),
            cx,
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_sm()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            Button::new(id)
                .ghost()
                .xsmall()
                .icon(gpui_kit_assets::IconName::Close)
                .tooltip(t("关闭"))
                .accessibility_label(t("关闭"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.dispatch(close.clone(), window, cx);
                })),
        )
}

impl EditorView {
    fn today_string(&self) -> String {
        eirvan_document::productivity::format_date(self.today())
    }

    /// Records a document in 最近编辑 (settings, newest first).
    /// Called on open and on save; paths only, never content.
    pub(super) fn record_recent_edit(&self, path: &Path) {
        let mut list: Vec<RecentEdit> = self
            .shared
            .settings()
            .recent_edits
            .into_iter()
            .map(|(path, at)| RecentEdit { path, at })
            .collect();
        push_recent(&mut list, &path.to_string_lossy(), now_secs());
        self.shared.update_settings(|settings| {
            settings.recent_edits = list.into_iter().map(|e| (e.path, e.at)).collect();
        });
    }

    // ---- AI continue / polish ----

    /// Sync every AI input from settings (panel open + settings
    /// drawer both show the same values).
    pub(super) fn sync_ai_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.shared.settings();
        self.ai_endpoint_input.update(cx, |input, cx| {
            input.set_value(settings.ai_endpoint, window, cx)
        });
        self.ai_model_input.update(cx, |input, cx| {
            input.set_value(settings.ai_model, window, cx)
        });
        self.ai_key_input.update(cx, |input, cx| {
            input.set_value(settings.ai_api_key, window, cx)
        });
        self.ai_context_input.update(cx, |input, cx| {
            input.set_value(settings.ai_context_chars.to_string(), window, cx)
        });
        self.ai_temperature_input.update(cx, |input, cx| {
            input.set_value(settings.ai_temperature.to_string(), window, cx)
        });
        self.ai_timeout_input.update(cx, |input, cx| {
            input.set_value(settings.ai_timeout_secs.to_string(), window, cx)
        });
    }

    pub(super) fn open_ai_writing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_ai_inputs(window, cx);
        if self.ai_panel.is_none() {
            self.ai_panel = Some(AiState {
                polish: false,
                running: false,
                note: String::new(),
            });
        }
        cx.notify();
    }

    /// Read + clamp every AI field from the inputs and persist
    /// them (the user's own key, on this machine only). Returns
    /// the effective values so generate/test use exactly what
    /// was saved. Bad numbers fall back to the saved value and
    /// the input is rewritten with the clamped number, so what
    /// the user sees is what will be sent.
    fn collect_ai_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (String, String, String) {
        let endpoint = self.ai_endpoint_input.read(cx).value().trim().to_owned();
        let model = self.ai_model_input.read(cx).value().trim().to_owned();
        let key = self.ai_key_input.read(cx).value().trim().to_owned();
        let saved = self.shared.settings();
        let context = self
            .ai_context_input
            .read(cx)
            .value()
            .trim()
            .parse::<u32>()
            .unwrap_or(saved.ai_context_chars);
        let context = clamp_ai_context_chars(context) as u32;
        let temperature = clamp_ai_temperature(
            self.ai_temperature_input
                .read(cx)
                .value()
                .trim()
                .parse::<f32>()
                .unwrap_or(saved.ai_temperature),
        );
        let timeout = clamp_ai_timeout_secs(
            self.ai_timeout_input
                .read(cx)
                .value()
                .trim()
                .parse::<u32>()
                .unwrap_or(saved.ai_timeout_secs),
        ) as u32;
        self.shared.update_settings(|settings| {
            settings.ai_endpoint = endpoint.clone();
            settings.ai_model = model.clone();
            settings.ai_api_key = key.clone();
            settings.ai_context_chars = context;
            settings.ai_temperature = temperature;
            settings.ai_timeout_secs = timeout;
        });
        self.ai_context_input.update(cx, |input, cx| {
            input.set_value(context.to_string(), window, cx)
        });
        self.ai_temperature_input.update(cx, |input, cx| {
            input.set_value(temperature.to_string(), window, cx)
        });
        self.ai_timeout_input.update(cx, |input, cx| {
            input.set_value(timeout.to_string(), window, cx)
        });
        (endpoint, model, key)
    }

    pub(super) fn save_ai_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.collect_ai_settings(window, cx);
        self.report(t("AI 设置已保存到本地设置"), cx);
        cx.notify();
    }

    /// Preset provider: fills endpoint + default model (custom
    /// leaves the fields alone), keeps the typed key.
    pub(super) fn ai_provider_pick(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(provider) = ai_provider(id) else {
            return;
        };
        self.shared.update_settings(|settings| {
            settings.ai_provider = provider.id.to_owned();
            if !provider.endpoint.is_empty() {
                settings.ai_endpoint = provider.endpoint.to_owned();
                settings.ai_model = provider.model.to_owned();
            }
        });
        self.sync_ai_inputs(window, cx);
        cx.notify();
    }

    /// Validate endpoint/model/key for a real request; on
    /// failure the human reason is reported and `None` returned.
    fn ai_request_target(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(String, String, String)> {
        let (endpoint_raw, model, key) = self.collect_ai_settings(window, cx);
        let url = match ai_endpoint_url(&endpoint_raw) {
            Ok(url) => url,
            Err(_) => {
                self.report(
                    t("先填 AI 接口地址，如 https://api.openai.com/v1（OpenAI 兼容接口）"),
                    cx,
                );
                return None;
            }
        };
        if model.is_empty() {
            self.report(t("先填模型名，如 gpt-4o-mini、deepseek-chat"), cx);
            return None;
        }
        let provider = self.shared.settings().ai_provider;
        if key.is_empty() && ai_key_required(&provider, &endpoint_raw) {
            self.report(t("先填你自己的 API key（只存在本地设置里）"), cx);
            return None;
        }
        Some((url, model, key))
    }

    /// One real chat-completions call on a background thread.
    /// Streaming deltas are pushed through `progress` as the
    /// accumulated text; the return value is the full reply or
    /// a human-readable failure (headline + provider detail).
    fn ai_call(call: AiCall) -> Result<String, String> {
        let AiCall {
            url,
            model,
            key,
            system,
            user,
            temperature,
            stream,
            timeout_secs,
            progress,
            human_errors,
        } = call;
        let human = |status: u16, detail: &str| -> String {
            if human_errors {
                t(ai_error_human(status, detail)).to_owned()
            } else {
                detail.to_owned()
            }
        };
        let body = ai_request_body_ex(&model, &system, &user, temperature, stream);
        let agent = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .http_status_as_error(false)
                .proxy(eirvan_update::server_proxy())
                .timeout_global(Some(Duration::from_secs(timeout_secs)))
                .build(),
        );
        let mut builder = ureq::http::Request::builder()
            .method(ureq::http::Method::POST)
            .uri(&url)
            .header("content-type", "application/json")
            .header("user-agent", "EIRVAN AI writing");
        if !key.is_empty() {
            builder = builder.header("authorization", format!("Bearer {key}"));
        }
        let request = builder
            .body(body)
            .map_err(|error| format!("{}（{error}）", human(0, &error.to_string())))?;
        let mut response = agent
            .run(request)
            .map_err(|error| format!("{}（{error}）", human(0, &error.to_string())))?;
        let status = response.status().as_u16();
        if stream && (200..300).contains(&status) {
            let reader = BufReader::new(
                response
                    .body_mut()
                    .with_config()
                    .limit(8 * 1024 * 1024)
                    .reader(),
            );
            let mut full = String::new();
            for line in reader.lines() {
                let line =
                    line.map_err(|error| format!("{}（{error}）", human(0, &error.to_string())))?;
                match ai_parse_stream_line(&line) {
                    Some(Ok(delta)) => {
                        full.push_str(&delta);
                        if let Some(progress) = &progress {
                            let _ = progress.send(full.clone());
                        }
                    }
                    Some(Err(message)) => {
                        return Err(format!("{}（{message}）", human(status, &message)));
                    }
                    None => {}
                }
            }
            let full = full.trim().to_owned();
            if full.is_empty() {
                return Err(t("AI 没有返回内容，换个模型或稍后再试").to_owned());
            }
            return Ok(full);
        }
        let mut bytes = Vec::new();
        response
            .body_mut()
            .with_config()
            .limit(4 * 1024 * 1024)
            .reader()
            .read_to_end(&mut bytes)
            .map_err(|error| format!("{}（{error}）", human(0, &error.to_string())))?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        match ai_parse_response(&text) {
            Ok(content) => Ok(content),
            Err(message) => Err(format!(
                "{}（HTTP {status}：{message}）",
                human(status, &message)
            )),
        }
    }

    /// 测试连接： a real minimal request with the current
    /// endpoint/model/key; the result is reported in words in
    /// both the panel and the settings section.
    pub(super) fn ai_test_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ai_test_running {
            return;
        }
        let Some((url, model, key)) = self.ai_request_target(window, cx) else {
            return;
        };
        let settings = self.shared.settings();
        let human_errors = self.feature("human_errors", cx);
        let model_name = model.clone();
        self.ai_test_running = true;
        self.ai_test_ok = None;
        self.ai_test_note = t("正在测试连接…（真发一条请求）").to_owned();
        cx.notify();
        let started = std::time::Instant::now();
        let work = cx.background_spawn(async move {
            Self::ai_call(AiCall {
                url,
                model,
                key,
                system: "你是连接测试助手。".to_owned(),
                user: "只回复两个字：正常".to_owned(),
                temperature: 0.,
                stream: false,
                timeout_secs: clamp_ai_timeout_secs(settings.ai_timeout_secs),
                progress: None,
                human_errors,
            })
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let millis = started.elapsed().as_millis();
            this.update_in(cx, |this, _, cx| {
                this.ai_test_running = false;
                this.ai_test_ok = Some(result.is_ok());
                this.ai_test_note = match result {
                    Ok(reply) => tf(
                        "连接正常 · {model} · {millis} 毫秒（回了「{reply}」）",
                        &[
                            ("model", model_name),
                            ("millis", millis.to_string()),
                            ("reply", reply.chars().take(20).collect::<String>()),
                        ],
                    ),
                    Err(error) => tf(
                        "连接失败 · {model}：{error}",
                        &[("model", model_name), ("error", error)],
                    ),
                };
                if let Some(state) = &mut this.ai_panel {
                    state.note = this.ai_test_note.clone();
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn ai_generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ai_panel.as_ref().is_some_and(|state| state.running) {
            return;
        }
        let Some((url, model, key)) = self.ai_request_target(window, cx) else {
            return;
        };
        let settings = self.shared.settings();
        let scope = AiSendScope::from_setting(settings.ai_send_scope);
        let polish = self.ai_panel.as_ref().is_some_and(|state| state.polish);
        let text = self.tab().session.text();
        let range = self.tab().editor.read(cx).selected_range();
        let selection = text.get(range.clone()).unwrap_or_default().to_owned();
        let before = text.get(..range.start).unwrap_or_default().to_owned();
        let (system, user) = ai_prompt_with(
            if polish {
                AiMode::Polish
            } else {
                AiMode::Continue
            },
            &before,
            &selection,
            &text,
            scope,
            clamp_ai_context_chars(settings.ai_context_chars),
        );
        if user.trim().is_empty() {
            self.report(
                match scope {
                    AiSendScope::SelectionOnly => {
                        t("发送范围是「只发选中文字」，先在文档里选中一段再生成")
                    }
                    _ => t("文档还是空的，先写一点再让 AI 续写或润色"),
                },
                cx,
            );
            return;
        }
        if let Some(state) = &mut self.ai_panel {
            state.running = true;
            state.note = t("正在请求 AI…（界面可继续用）").to_owned();
        }
        cx.notify();
        let stream = settings.ai_stream;
        let human_errors = self.feature("human_errors", cx);
        let (progress_tx, progress_rx) = std::sync::mpsc::channel::<String>();
        let work = cx.background_spawn(async move {
            Self::ai_call(AiCall {
                url,
                model,
                key,
                system,
                user,
                temperature: settings.ai_temperature,
                stream,
                timeout_secs: clamp_ai_timeout_secs(settings.ai_timeout_secs),
                progress: stream.then_some(progress_tx),
                human_errors,
            })
        });
        cx.spawn_in(window, async move |this, cx| {
            // Poll streamed partials while the request runs so
            // the result box fills token by token.
            let mut work = Box::pin(work);
            let result = loop {
                let mut latest: Option<String> = None;
                while let Ok(partial) = progress_rx.try_recv() {
                    latest = Some(partial);
                }
                if let Some(partial) = latest {
                    this.update_in(cx, |this, window, cx| {
                        this.ai_result_input
                            .update(cx, |input, cx| input.set_value(partial, window, cx));
                        cx.notify();
                    })
                    .ok();
                }
                let waker = std::task::Waker::noop();
                let mut poll_cx = std::task::Context::from_waker(waker);
                match std::future::Future::poll(work.as_mut(), &mut poll_cx) {
                    std::task::Poll::Ready(result) => break result,
                    std::task::Poll::Pending => {
                        cx.background_executor()
                            .timer(Duration::from_millis(80))
                            .await;
                    }
                }
            };
            this.update_in(cx, |this, window, cx| {
                this.ai_test_ok = Some(result.is_ok());
                if let Some(state) = &mut this.ai_panel {
                    state.running = false;
                    state.note = match &result {
                        Ok(_) => t("生成好了，检查后插入或替换。").to_owned(),
                        Err(error) => tf("AI 请求失败：{error}", &[("error", error.clone())]),
                    };
                }
                if let Ok(content) = result {
                    this.ai_result_input
                        .update(cx, |input, cx| input.set_value(content, window, cx));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn ai_result_text(&self, cx: &App) -> String {
        self.ai_result_input.read(cx).value().trim().to_owned()
    }

    /// Inserts the AI result at the cursor (continue) — the result
    /// box stays editable, so what inserts is what the user sees.
    pub(super) fn ai_insert_result(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let result = self.ai_result_text(cx);
        if result.is_empty() {
            self.report(t("还没有 AI 结果，先点「生成」"), cx);
            return;
        }
        let editor = self.tab().editor.clone();
        editor.update(cx, |editor, cx| {
            editor.insert(result, window, cx);
            editor.focus(window, cx);
        });
        self.report(t("已插入 AI 结果"), cx);
        cx.notify();
    }

    /// Replaces the current selection (or the whole document when
    /// nothing is selected, matching what polish was sent).
    pub(super) fn ai_replace_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let result = self.ai_result_text(cx);
        if result.is_empty() {
            self.report(t("还没有 AI 结果，先点「生成」"), cx);
            return;
        }
        let editor = self.tab().editor.clone();
        let text = editor.read(cx).value().to_string();
        let range = editor.read(cx).selected_range();
        let (new_text, cursor) = if range.is_empty() {
            let cursor = result.len();
            (result, cursor)
        } else {
            let mut new_text = String::with_capacity(text.len() + result.len());
            new_text.push_str(&text[..range.start]);
            new_text.push_str(&result);
            let cursor = new_text.len();
            new_text.push_str(&text[range.end..]);
            (new_text, cursor)
        };
        editor.update(cx, |editor, cx| {
            editor.set_value(new_text, window, cx);
            editor.set_selected_range(cursor..cursor, cx);
            editor.focus(window, cx);
        });
        self.report(t("已用 AI 结果替换"), cx);
        cx.notify();
    }

    /// Detailed AI settings fields, shared by the AI panel and
    /// the settings「编辑」section so the two can never drift:
    /// preset providers, endpoint/model/key, context length,
    /// send scope, temperature, timeout, streaming, save +
    /// test-connection with a human result line.
    pub(super) fn ai_fields(
        &self,
        id_prefix: &'static str,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let settings = self.shared.settings();
        let provider = settings.ai_provider.clone();
        let scope = settings.ai_send_scope.min(2);
        let stream = settings.ai_stream;
        let label = |text: &'static str| div().flex_none().w(px(72.)).text_sm().child(text);
        let mut providers = h_flex().flex_wrap().gap_1();
        for preset in AI_PROVIDERS {
            let id = preset.id.to_owned();
            providers = providers.child(
                Button::new(format!("{id_prefix}-provider-{}", preset.id))
                    .small()
                    .flex_none()
                    .selected(provider == preset.id)
                    .label(t(preset.name))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.dispatch(Command::AiProviderPick(id.clone()), window, cx);
                    })),
            );
        }
        let mut scopes = h_flex().flex_wrap().gap_1();
        for (value, name) in [
            (0u8, t("智能（推荐）")),
            (1u8, t("只发选中文字")),
            (2u8, t("发全文")),
        ] {
            scopes = scopes.child(
                Button::new(format!("{id_prefix}-scope-{value}"))
                    .small()
                    .flex_none()
                    .selected(scope == value)
                    .label(name)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.dispatch(Command::AiSendScope(value), window, cx);
                    })),
            );
        }
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .items_start()
                    .gap_2()
                    .child(label(t("服务商")))
                    .child(div().flex_1().min_w_0().child(providers)),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(label(t("接口地址")))
                    .child(div().flex_1().min_w_0().child(Input::new(&self.ai_endpoint_input).cleanable(true).small())),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(label(t("模型")))
                    .child(div().flex_1().min_w_0().child(Input::new(&self.ai_model_input).cleanable(true).small())),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(label(t("API key")))
                    .child(div().flex_1().min_w_0().child(Input::new(&self.ai_key_input).cleanable(true).small())),
            )
            .child(div().text_xs().text_color(cx.theme().muted_foreground).child(t(
                "key 只存在这台电脑的本地设置里，导出用户数据时会被去掉，只发给你填的这个接口地址。http:// 地址（本地模型除外）key 在网络上可被读到，建议用 https://。本地 Ollama 可以不填 key。",
            )))
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(label(t("上下文长度")))
                    .child(div().w(px(84.)).flex_none().child(Input::new(&self.ai_context_input).cleanable(true).small()))
                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child(t("字（500–128000，润色发两倍）"))),
            )
            .child(
                h_flex()
                    .items_start()
                    .gap_2()
                    .child(label(t("发送范围")))
                    .child(div().flex_1().min_w_0().child(scopes)),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(label(t("温度")))
                    .child(div().w(px(64.)).flex_none().child(Input::new(&self.ai_temperature_input).cleanable(true).small()))
                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child(t("0–2，越低越稳，越高越发散"))),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(label(t("超时")))
                    .child(div().w(px(64.)).flex_none().child(Input::new(&self.ai_timeout_input).cleanable(true).small()))
                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child(t("秒（5–600）"))),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(label(t("流式输出")))
                    .child(
                        Button::new(format!("{id_prefix}-stream"))
                            .small()
                            .flex_none()
                            .selected(stream)
                            .label(if stream { t("开") } else { t("关") })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::AiToggleStream, window, cx);
                            })),
                    )
                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child(t("开：边生成边显示；关：等全部生成完"))),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new(format!("{id_prefix}-save"))
                            .small()
                            .flex_none()
                            .label(t("保存设置"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::AiSaveSettings, window, cx);
                            })),
                    )
                    .child(
                        Button::new(format!("{id_prefix}-test"))
                            .small()
                            .flex_none()
                            .label(if self.ai_test_running {
                                t("测试中…")
                            } else {
                                t("测试连接")
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dispatch(Command::AiTestConnection, window, cx);
                            })),
                    ),
            )
            .when(!self.ai_test_note.is_empty(), |this| {
                this.child(div().text_sm().child(self.ai_test_note.clone()))
            })
            .into_any_element()
    }

    /// Connection status, visible before generating: dot +
    /// verdict (untested / testing / ok with model+latency /
    /// failure reason) + a test button that is never buried
    /// at the bottom of the settings scroll.
    fn ai_status_row(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let settings = self.shared.settings();
        let (dot, text) = if self.ai_test_running {
            (cx.theme().warning, t("正在测试连接…").to_owned())
        } else if !self.ai_test_note.is_empty() {
            (
                if self.ai_test_ok == Some(true) {
                    cx.theme().success
                } else {
                    cx.theme().danger
                },
                self.ai_test_note.clone(),
            )
        } else if settings.ai_endpoint.trim().is_empty() || settings.ai_model.trim().is_empty() {
            (
                cx.theme().muted_foreground,
                t("还没填接口地址和模型").to_owned(),
            )
        } else {
            (
                cx.theme().muted_foreground,
                tf("未测试 · {model}", &[("model", settings.ai_model.clone())]),
            )
        };
        h_flex()
            .items_center()
            .gap_2()
            .p_2()
            .rounded(px(design::radius::CARD))
            .bg(cx.theme().muted.opacity(0.4))
            .child(div().w(px(9.)).h(px(9.)).flex_none().rounded_full().bg(dot))
            .child(div().flex_1().min_w_0().text_sm().child(text))
            .child(
                Button::new("ai-test-connection")
                    .small()
                    .flex_none()
                    .icon(gpui_kit_assets::IconName::PlugZap)
                    .label(if self.ai_test_running {
                        t("测试中…")
                    } else {
                        t("测试连接")
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.dispatch(Command::AiTestConnection, window, cx);
                    })),
            )
            .into_any_element()
    }

    pub(super) fn ai_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let state = self.ai_panel.as_ref()?;
        let polish = state.polish;
        let running = state.running;
        let note = state.note.clone();
        Some(
            writing_shell(self, "ai", 500., cx)
                .child(panel_header(
                    "writing-close-ai",
                    t("AI 续写/润色"),
                    gpui_kit_assets::IconName::Sparkles,
                    Command::CloseAiWriting,
                    cx,
                ))
                .child(self.ai_status_row(cx))
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("ai-mode-continue")
                                .small()
                                .selected(!polish)
                                .label(t("续写"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::AiSetMode(false), window, cx);
                                })),
                        )
                        .child(
                            Button::new("ai-mode-polish")
                                .small()
                                .selected(polish)
                                .label(t("润色"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::AiSetMode(true), window, cx);
                                })),
                        )
                        .child(div().flex_1())
                        .child(
                            Button::new("ai-generate")
                                .small()
                                .label(if running {
                                    t("生成中…")
                                } else {
                                    t("生成")
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::AiGenerate, window, cx);
                                })),
                        ),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(t("模型配置在设置「AI 模型」里，续写与润色共用")),
                        )
                        .child(
                            Button::new("ai-open-model-settings")
                                .ghost()
                                .small()
                                .flex_none()
                                .icon(gpui_kit_assets::IconName::Settings)
                                .label(t("模型配置"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::SettingsCategory(8), window, cx);
                                })),
                        ),
                )
                .when(running, |this| this.child(self.skeleton_lines(3, cx)))
                .child(
                    div()
                        .h(px(130.))
                        .child(Textarea::new(&self.ai_result_input).h_full()),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            Button::new("ai-insert")
                                .small()
                                .label(t("插入光标处"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::AiInsertResult, window, cx);
                                })),
                        )
                        .child(
                            Button::new("ai-replace")
                                .small()
                                .label(t("替换选中/全文"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::AiReplaceSelection, window, cx);
                                })),
                        )
                        .child(
                            Button::new("ai-copy")
                                .small()
                                .label(t("复制结果"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::AiCopyResult, window, cx);
                                })),
                        ),
                )
                .when(!note.is_empty(), |this| {
                    this.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(note),
                    )
                })
                .into_any_element(),
        )
    }

    /// AI model configuration, settings「AI 模型」category only
    /// (connection test included); 续写/润色 share this config
    /// and their panel only shows status + this entry.
    pub(super) fn ai_settings_section(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        v_flex()
            .gap_2()
            .child(self.ai_status_row(cx))
            .child(self.ai_fields("ai-settings", cx))
            .into_any_element()
    }

    // ---- Template library ----

    pub(super) fn open_templates(&mut self, cx: &mut Context<Self>) {
        let mut items: Vec<(String, String, String, bool)> = BUILTIN_TEMPLATES
            .iter()
            .map(|tpl| {
                (
                    tpl.title.to_owned(),
                    tpl.category.to_owned(),
                    tpl.body.to_owned(),
                    false,
                )
            })
            .collect();
        let mut note = String::new();
        if let Some(vault) = &self.vault {
            let dir = vault.join(".eirvan").join("templates");
            if let Ok(read) = std::fs::read_dir(&dir) {
                let mut paths: Vec<PathBuf> = read
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| {
                        path.extension()
                            .and_then(|ext| ext.to_str())
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
                    })
                    .collect();
                paths.sort();
                for path in paths.into_iter().take(100) {
                    if let Ok(body) = std::fs::read_to_string(&path) {
                        let title = path
                            .file_stem()
                            .map(|stem| stem.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        items.push((title, t("我的模板").to_owned(), body, true));
                    }
                }
            }
        } else {
            note = t("还没打开仓库，先只能用内置模板；打开仓库后可把当前文档存为自己的模板。")
                .to_owned();
        }
        self.templates_panel = Some(TemplateState { items, note });
        cx.notify();
    }

    fn rendered_template(&self, index: usize) -> Option<(String, String)> {
        let state = self.templates_panel.as_ref()?;
        let (title, _, body, _) = state.items.get(index)?;
        Some((
            title.clone(),
            render_template(body, title, &self.today_string()),
        ))
    }

    pub(super) fn template_new(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((title, body)) = self.rendered_template(index) else {
            return;
        };
        self.templates_panel = None;
        let mut session = Session::default();
        session.set_text(&body);
        if self.feature("multi_tab", cx) {
            self.push_tab(session, window, cx);
        } else {
            self.tab_mut().session = session;
            let editor = self.tab().editor.clone();
            editor.update(cx, |editor, cx| editor.set_value(body, window, cx));
            self.folder_active = false;
            self.reveal_document_panel(window, cx);
        }
        self.focus_active_editor(window, cx);
        self.report(tf("已用模板「{title}」新建文档", &[("title", title)]), cx);
        cx.notify();
    }

    pub(super) fn template_insert(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((title, body)) = self.rendered_template(index) else {
            return;
        };
        let editor = self.tab().editor.clone();
        editor.update(cx, |editor, cx| {
            editor.insert(body, window, cx);
            editor.focus(window, cx);
        });
        self.report(tf("已插入模板「{title}」", &[("title", title)]), cx);
        cx.notify();
    }

    /// Saves the current document as a user template in the vault's
    /// `.eirvan/templates/` (plain Markdown, `{{title}}`/`{{date}}`
    /// placeholders work in it too).
    pub(super) fn template_save_current(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault.clone() else {
            self.report(
                t("先打开仓库文件夹，模板存在仓库的 .eirvan/templates 里"),
                cx,
            );
            return;
        };
        let dir = vault.join(".eirvan").join("templates");
        if let Err(error) = std::fs::create_dir_all(&dir) {
            self.report(
                tf("建模板文件夹失败：{error}", &[("error", error.to_string())]),
                cx,
            );
            return;
        }
        let base = self
            .tab()
            .session
            .path()
            .and_then(Path::file_stem)
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| t("我的模板").to_owned());
        let mut path = dir.join(format!("{base}.md"));
        let mut n = 2;
        while path.exists() {
            path = dir.join(format!("{base} {n}.md"));
            n += 1;
        }
        match std::fs::write(&path, self.tab().session.text()) {
            Ok(()) => {
                self.report(tf("已存为模板：{name}", &[("name", base)]), cx);
                self.open_templates(cx);
            }
            Err(error) => self.report(
                tf("存模板失败：{error}", &[("error", error.to_string())]),
                cx,
            ),
        }
        cx.notify();
    }

    pub(super) fn templates_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let state = self.templates_panel.as_ref()?;
        let mut list = v_flex()
            .id("template-list")
            .gap_1()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        for (index, (title, category, _, is_user)) in state.items.iter().enumerate() {
            let title = title.clone();
            let category = category.clone();
            let is_user = *is_user;
            list = list.child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .p_2()
                    .rounded(px(design::radius::ROW))
                    .border_1()
                    .border_color(cx.theme().border.opacity(design::hairline::SHELL))
                    .child(
                        gpui_component::Icon::new(gpui_kit_assets::IconName::LayoutTemplate)
                            .small(),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().child(title))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(if is_user {
                                        tf("{category} · 仓库模板", &[("category", category)])
                                    } else {
                                        category
                                    }),
                            ),
                    )
                    .child(
                        Button::new(("template-new", index))
                            .small()
                            .label(t("新建文档"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.dispatch(Command::TemplateNew(index), window, cx);
                            })),
                    )
                    .child(
                        Button::new(("template-insert", index))
                            .ghost()
                            .small()
                            .label(t("插入光标处"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.dispatch(Command::TemplateInsert(index), window, cx);
                            })),
                    ),
            );
        }
        Some(
            writing_shell(self, "templates", 440., cx)
                .child(panel_header(
                    "writing-close-templates",
                    t("模板库"),
                    gpui_kit_assets::IconName::LayoutTemplate,
                    Command::CloseTemplates,
                    cx,
                ))
                .child(div().text_xs().text_color(cx.theme().muted_foreground).child(t(
                    "点「新建文档」用模板开一篇新文档，点「插入光标处」把模板插进当前文档。模板里的 {{title}} 和 {{date}} 会自动换成模板名和今天日期。自己的模板放在仓库 .eirvan/templates 文件夹里（.md 文件），也可以把当前文档存为模板。",
                )))
                .child(list)
                .child(
                    Button::new("template-save-current")
                        .small()
                        .label(t("把当前文档存为模板"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dispatch(Command::TemplateSaveCurrent, window, cx);
                        })),
                )
                .when(!state.note.is_empty(), |this| {
                    this.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(state.note.clone()),
                    )
                })
                .into_any_element(),
        )
    }

    // ---- Full-text search with highlights ----

    pub(super) fn open_full_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.full_search_panel.is_none() {
            self.full_search_panel = Some(FullSearchState {
                all_docs: false,
                hits: Vec::new(),
                note: String::new(),
            });
        }
        self.full_search_input.update(cx, |input, cx| {
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn run_full_search(&mut self, cx: &mut Context<Self>) {
        let query = self.full_search_input.read(cx).value().trim().to_owned();
        let all_docs = self
            .full_search_panel
            .as_ref()
            .is_some_and(|state| state.all_docs);
        let mut hits: Vec<FullHit> = Vec::new();
        let mut note = String::new();
        if !query.is_empty() {
            if all_docs {
                let (notes, truncated, skipped_encrypted) = self.scan_notes();
                if notes.is_empty() {
                    // No vault: search open tabs instead.
                    for tab in &self.tabs {
                        let matches = find_matches(&tab.session.text(), &query);
                        if !matches.is_empty() {
                            hits.push(FullHit {
                                path: tab.session.path().map(Path::to_owned),
                                label: tab.name(),
                                matches,
                            });
                        }
                    }
                    note = t("还没打开仓库，只搜了已打开的标签页。").to_owned();
                } else {
                    for note_file in &notes {
                        if let Some(text) = self.note_text(&note_file.path) {
                            let matches = find_matches(&text, &query);
                            if !matches.is_empty() {
                                hits.push(FullHit {
                                    path: Some(note_file.path.clone()),
                                    label: note_file.rel.clone(),
                                    matches,
                                });
                            }
                        }
                        if hits.len() >= 100 {
                            break;
                        }
                    }
                    if truncated {
                        note.push_str(t("仓库笔记超过 1000 篇，只搜了前 1000 篇。"));
                    }
                    if skipped_encrypted {
                        note.push_str(t("加密文件夹里的笔记不参与搜索。"));
                    }
                }
            } else {
                let matches = find_matches(&self.tab().session.text(), &query);
                if !matches.is_empty() {
                    hits.push(FullHit {
                        path: None,
                        label: self.document_name(),
                        matches,
                    });
                }
            }
        }
        let total: usize = hits.iter().map(|hit| hit.matches.len()).sum();
        if let Some(state) = &mut self.full_search_panel {
            state.hits = hits;
            state.note = if query.is_empty() {
                String::new()
            } else if total == 0 {
                tf("没找到「{query}」", &[("query", query)])
            } else {
                let mut line = tf("共 {count} 处命中", &[("count", total.to_string())]);
                if !note.is_empty() {
                    line.push_str(&note);
                }
                line
            };
        }
        cx.notify();
    }

    pub(super) fn full_search_jump(
        &mut self,
        hit_index: usize,
        match_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((path, start, end)) = self.full_search_panel.as_ref().and_then(|state| {
            let hit = state.hits.get(hit_index)?;
            let found = hit.matches.get(match_index)?;
            Some((hit.path.clone(), found.start, found.end))
        }) else {
            return;
        };
        if let Some(path) = path {
            self.open_path(&path, window, cx);
        } else {
            self.folder_active = false;
            self.reveal_document_panel(window, cx);
        }
        // Select the match in the source editor (highlighted by the
        // selection) and focus it; offsets are byte ranges of the
        // same text the search ran on.
        let editor = self.tab().editor.clone();
        let len = editor.read(cx).value().len();
        if start <= len && end <= len {
            self.tab_mut().mode = Mode::Source;
            editor.update(cx, |editor, cx| {
                editor.set_selected_range(start..end, cx);
                editor.focus(window, cx);
            });
        }
        cx.notify();
    }

    pub(super) fn full_search_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let state = self.full_search_panel.as_ref()?;
        let all_docs = state.all_docs;
        let highlight = cx.theme().primary.opacity(0.35);
        let mut list = v_flex()
            .id("full-search-hits")
            .gap_1()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        for (hit_index, hit) in state.hits.iter().enumerate() {
            list = list.child(
                div()
                    .text_sm()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(tf(
                        "{label} · {count} 处",
                        &[
                            ("label", hit.label.clone()),
                            ("count", hit.matches.len().to_string()),
                        ],
                    )),
            );
            for (match_index, found) in hit.matches.iter().take(50).enumerate() {
                let mut row = h_flex()
                    .id(("full-hit", hit_index * 1000 + match_index))
                    .items_center()
                    .gap_1()
                    .p_1()
                    .rounded(px(design::radius::ROW))
                    .hover(|style| style.bg(cx.theme().muted.opacity(0.55)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.dispatch(
                                Command::FullSearchJump(hit_index, match_index),
                                window,
                                cx,
                            );
                        }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(tf("第 {line} 行", &[("line", found.line.to_string())])),
                    );
                let mut snippet = h_flex().flex_1().min_w_0().flex_wrap();
                for (segment, is_match) in &found.segments {
                    snippet = snippet.child(
                        div()
                            .text_sm()
                            .when(*is_match, |this| {
                                this.bg(highlight)
                                    .rounded_sm()
                                    .px_1()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                            })
                            .child(segment.clone()),
                    );
                }
                row = row.child(snippet);
                list = list.child(row);
            }
        }
        Some(
            writing_shell(self, "full-search", 480., cx)
                .child(panel_header(
                    "writing-close-full-search",
                    t("全文搜索"),
                    gpui_kit_assets::IconName::Search,
                    Command::CloseFullSearch,
                    cx,
                ))
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(div().flex_1().min_w_0().child(Input::new(&self.full_search_input).cleanable(true)))
                        .child(
                            Button::new("full-search-run")
                                .small()
                                .label(t("搜索"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::FullSearchRun, window, cx);
                                })),
                        ),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            Button::new("full-scope-current")
                                .small()
                                .selected(!all_docs)
                                .label(t("当前文档"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::FullSearchScope(false), window, cx);
                                })),
                        )
                        .child(
                            Button::new("full-scope-all")
                                .small()
                                .selected(all_docs)
                                .label(t("全部文档"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::FullSearchScope(true), window, cx);
                                })),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(160.))
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(t(
                                    "命中处高亮显示，点一条跳到原文并选中。文件搜索（Ctrl+Shift+F）也能按全文找文件。",
                                )),
                        ),
                )
                .when(!state.note.is_empty(), |this| {
                    this.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(state.note.clone()),
                    )
                })
                .child(list)
                .into_any_element(),
        )
    }

    // ---- Recent edits ----

    pub(super) fn recent_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.recent_open {
            return None;
        }
        let entries = self.shared.settings().recent_edits;
        let mut list = v_flex()
            .id("recent-list")
            .gap_1()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        for (index, (path, at)) in entries.iter().enumerate() {
            let path_buf = PathBuf::from(path);
            let name = path_buf
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.clone());
            let day = eirvan_document::productivity::format_date(
                eirvan_document::productivity::local_day(*at, local_utc_offset_secs()),
            );
            let exists = path_buf.exists();
            let target = path_buf.clone();
            list = list.child(
                h_flex()
                    .id(("recent-row", index))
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
                            this.dispatch(Command::RecentOpen(target.clone()), window, cx);
                        }),
                    )
                    .child(gpui_component::Icon::new(gpui_kit_assets::IconName::Clock).small())
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().child(name))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(if exists {
                                        tf(
                                            "{day} · {path}",
                                            &[("day", day), ("path", path.clone())],
                                        )
                                    } else {
                                        tf("{day} · 文件已不在原处", &[("day", day)])
                                    }),
                            ),
                    ),
            );
        }
        Some(
            writing_shell(self, "recent", 440., cx)
                .child(panel_header(
                    "writing-close-recent",
                    t("最近编辑"),
                    gpui_kit_assets::IconName::Clock,
                    Command::CloseRecentEdits,
                    cx,
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(t(
                            "最近打开或保存过的文档，点一条打开。只记路径和日期，不记内容。",
                        )),
                )
                .child(if entries.is_empty() {
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(t("还没有最近编辑记录，打开或保存一篇文档后这里就会出现。"))
                        .into_any_element()
                } else {
                    list.into_any_element()
                })
                .child(
                    Button::new("recent-clear")
                        .ghost()
                        .small()
                        .label(t("清空最近编辑"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dispatch(Command::RecentClear, window, cx);
                        })),
                )
                .into_any_element(),
        )
    }

    // ---- Favorites ----

    /// Favourite + pinned entries from the vault meta, as
    /// (path, is_dir, pinned). Files and folders both count.
    fn favorite_entries(&self) -> Vec<(PathBuf, bool, bool)> {
        let Some(vault) = &self.vault else {
            return Vec::new();
        };
        let mut out: Vec<(PathBuf, bool, bool)> = self
            .meta
            .entries
            .iter()
            .filter(|(_, meta)| meta.favorite || meta.pinned)
            .map(|(rel, meta)| {
                let path = vault.join(rel);
                let is_dir = path.is_dir();
                (path, is_dir, meta.pinned)
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    pub(super) fn favorite_current(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.tab().session.path().map(Path::to_owned) else {
            self.report(t("当前文档还没保存，先保存再收藏"), cx);
            return;
        };
        let Some(vault) = self.vault.clone() else {
            self.report(t("先打开仓库文件夹，收藏存在仓库里"), cx);
            return;
        };
        if !path.starts_with(&vault) {
            self.report(t("当前文档不在仓库里，收藏只记仓库内的文件"), cx);
            return;
        }
        let favorite = self.meta_for(&path).favorite;
        match self
            .meta
            .update(&vault, &path, |meta| meta.favorite = !favorite)
        {
            Ok(()) => {
                self.refresh_tree(cx);
                self.report(
                    if favorite {
                        t("已取消收藏")
                    } else {
                        t("已收藏当前文档，在收藏夹里能找到")
                    },
                    cx,
                );
            }
            Err(error) => self.report(
                tf("收藏保存失败：{error}", &[("error", error.to_string())]),
                cx,
            ),
        }
        cx.notify();
    }

    pub(super) fn favorite_remove(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(vault) = self.vault.clone() else {
            return;
        };
        match self.meta.update(&vault, &path, |meta| {
            meta.favorite = false;
            meta.pinned = false;
        }) {
            Ok(()) => {
                self.refresh_tree(cx);
                self.report(t("已移出收藏夹"), cx);
            }
            Err(error) => self.report(
                tf("移出收藏失败：{error}", &[("error", error.to_string())]),
                cx,
            ),
        }
        cx.notify();
    }

    pub(super) fn favorites_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.favorites_open {
            return None;
        }
        let entries = self.favorite_entries();
        let mut list = v_flex()
            .id("favorites-list")
            .gap_1()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        for (index, (path, is_dir, pinned)) in entries.iter().enumerate() {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string_lossy().into_owned());
            let rel = self
                .vault
                .as_ref()
                .and_then(|vault| path.strip_prefix(vault).ok())
                .map(|rel| rel.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|| path.to_string_lossy().into_owned());
            let target = path.clone();
            let remove = path.clone();
            let is_dir = *is_dir;
            let pinned = *pinned;
            list = list.child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .p_2()
                    .rounded(px(design::radius::ROW))
                    .border_1()
                    .border_color(cx.theme().border.opacity(design::hairline::SHELL))
                    .child(
                        gpui_component::Icon::new(if is_dir {
                            gpui_kit_assets::IconName::Folder
                        } else {
                            gpui_kit_assets::IconName::Star
                        })
                        .small(),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().child(name))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(if pinned {
                                        tf("{rel} · 置顶", &[("rel", rel)])
                                    } else {
                                        rel
                                    }),
                            ),
                    )
                    .child(
                        Button::new(("favorite-open", index))
                            .small()
                            .label(t("打开"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.dispatch(
                                    Command::FavoriteOpen(target.clone(), is_dir),
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        Button::new(("favorite-remove", index))
                            .ghost()
                            .small()
                            .label(t("移出"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.dispatch(Command::FavoriteRemove(remove.clone()), window, cx);
                            })),
                    ),
            );
        }
        Some(
            writing_shell(self, "favorites", 440., cx)
                .child(panel_header(
                    "writing-close-favorites",
                    t("收藏夹"),
                    gpui_kit_assets::IconName::Star,
                    Command::CloseFavorites,
                    cx,
                ))
                .child(div().text_xs().text_color(cx.theme().muted_foreground).child(t(
                    "收藏和置顶的文件、文件夹都在这里，点「打开」直接打开。文件搜索里搜「收藏」或切到「收藏」范围也能找。",
                )))
                .child(if entries.is_empty() {
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(if self.vault.is_none() {
                            t("还没打开仓库文件夹，收藏存在仓库里。")
                        } else {
                            t("还没有收藏。在文档库右键文件或文件夹选「收藏」，或点下方收藏当前文档。")
                        })
                        .into_any_element()
                } else {
                    list.into_any_element()
                })
                .child(
                    Button::new("favorite-current")
                        .small()
                        .label(t("收藏/取消收藏当前文档"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dispatch(Command::FavoriteCurrent, window, cx);
                        })),
                )
                .into_any_element(),
        )
    }

    // ---- Split compare ----

    pub(super) fn open_split_compare(&mut self, cx: &mut Context<Self>) {
        let (notes, truncated, skipped_encrypted) = self.scan_notes();
        let current = self.tab().session.path().map(Path::to_owned);
        let mut candidates: Vec<(PathBuf, String)> = notes
            .into_iter()
            .filter(|note| Some(&note.path) != current.as_ref())
            .map(|note| (note.path, note.rel))
            .collect();
        if candidates.is_empty() {
            for tab in &self.tabs {
                if let Some(path) = tab.session.path()
                    && Some(path) != current.as_deref()
                {
                    candidates.push((path.to_owned(), tab.name()));
                }
            }
        }
        let mut note =
            t("选一篇和当前文档对照，左右两栏按行对齐，只在左边有的标红、只在右边有的标绿。")
                .to_owned();
        if truncated {
            note.push_str(t("仓库笔记超过 1000 篇，只列了前 1000 篇。"));
        }
        if skipped_encrypted {
            note.push_str(t("加密文件夹里的笔记不参与对照。"));
        }
        self.split_panel = Some(SplitState {
            other_label: String::new(),
            rows: Vec::new(),
            candidates,
            note,
            swapped: false,
        });
        cx.notify();
    }

    pub(super) fn split_pick(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(other) = self.note_text(&path) else {
            self.report(t("读不到这篇文档（太大或已不在原处）"), cx);
            return;
        };
        let current = self.tab().session.text();
        let label = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if let Some(state) = &mut self.split_panel {
            state.rows = if state.swapped {
                diff_lines(&other, &current)
            } else {
                diff_lines(&current, &other)
            };
            state.other_label = label;
            if state.rows.len() >= eirvan_document::writing::DIFF_ROW_CAP {
                state.note = t("文档太长，对照只显示前 4000 行。").to_owned();
            }
        }
        cx.notify();
    }

    pub(super) fn split_overlay(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let state = self.split_panel.as_ref()?;
        let current_name = self.document_name();
        let (left_name, right_name) = if state.swapped {
            (state.other_label.clone(), current_name)
        } else {
            (current_name, state.other_label.clone())
        };
        let mut body = v_flex().gap_2();
        if state.rows.is_empty() {
            let mut list = v_flex()
                .id("split-candidates")
                .gap_1()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll();
            for (index, (path, label)) in state.candidates.iter().enumerate() {
                let target = path.clone();
                list = list.child(
                    h_flex()
                        .id(("split-candidate", index))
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
                                this.dispatch(Command::SplitPick(target.clone()), window, cx);
                            }),
                        )
                        .child(
                            gpui_component::Icon::new(gpui_kit_assets::IconName::FileText).small(),
                        )
                        .child(div().flex_1().min_w_0().text_sm().child(label.clone())),
                );
            }
            body = body.child(if state.candidates.is_empty() {
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t("没有可对照的文档，先打开仓库或再打开一篇文档。"))
                    .into_any_element()
            } else {
                list.into_any_element()
            });
        } else {
            let mut rows = v_flex()
                .id("split-rows")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll();
            for row in state.rows.iter().take(600) {
                let (left_bg, right_bg) = match row.kind {
                    DiffKind::Same => (cx.theme().popover, cx.theme().popover),
                    DiffKind::OnlyLeft => (
                        gpui::hsla(0., 0.7, 0.55, 0.18),
                        cx.theme().muted.opacity(0.3),
                    ),
                    DiffKind::OnlyRight => (
                        cx.theme().muted.opacity(0.3),
                        gpui::hsla(0.36, 0.6, 0.45, 0.20),
                    ),
                };
                rows = rows.child(
                    h_flex()
                        .items_start()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .px_2()
                                .py_1()
                                .bg(left_bg)
                                .text_sm()
                                .child(if row.left.is_empty() {
                                    " ".to_owned()
                                } else {
                                    row.left.clone()
                                }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .px_2()
                                .py_1()
                                .bg(right_bg)
                                .text_sm()
                                .child(if row.right.is_empty() {
                                    " ".to_owned()
                                } else {
                                    row.right.clone()
                                }),
                        ),
                );
            }
            body = body
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .text_sm()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(left_name),
                        )
                        .child(
                            div()
                                .flex_1()
                                .text_sm()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(right_name),
                        )
                        .child(
                            Button::new("split-swap")
                                .ghost()
                                .xsmall()
                                .label(t("左右互换"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.dispatch(Command::SplitSwap, window, cx);
                                })),
                        ),
                )
                .child(rows);
        }
        Some(
            writing_shell(self, "split", 760., cx)
                .child(panel_header(
                    "writing-close-split",
                    t("分屏对照"),
                    gpui_kit_assets::IconName::Columns2,
                    Command::CloseSplitCompare,
                    cx,
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(state.note.clone()),
                )
                .child(body)
                .into_any_element(),
        )
    }

    // ---- Touchpad gestures ----

    /// Scroll handler for the document area: pinch (Ctrl+wheel)
    /// zooms the editor font, two-finger horizontal swipe switches
    /// tabs, everything else scrolls normally. Goes through
    /// dispatch so the `touchpad_gestures` switch gates it; the
    /// settings toggle gates it too.
    pub(super) fn gesture_scroll(&self, element: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        element.on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, window, cx| {
            if !this.shared.settings().touchpad_gestures {
                return;
            }
            let (delta_x, delta_y) = match event.delta {
                gpui::ScrollDelta::Lines(delta) => (delta.x * 16., delta.y * 16.),
                gpui::ScrollDelta::Pixels(delta) => (delta.x.as_f32(), delta.y.as_f32()),
            };
            // Ctrl+wheel line notches: one notch (3 lines) is
            // one zoom step, matching the file-surface zoom.
            let delta_y =
                if event.modifiers.control && matches!(event.delta, gpui::ScrollDelta::Lines(_)) {
                    delta_y / 3. * 50. / 16.
                } else {
                    delta_y
                };
            let (action, accumulated) = classify_gesture(
                event.modifiers.control,
                delta_x,
                delta_y,
                this.gesture_acc_x,
            );
            this.gesture_acc_x = accumulated;
            match action {
                GestureAction::Zoom(steps) if steps != 0 => {
                    cx.stop_propagation();
                    window.prevent_default();
                    this.dispatch(Command::GestureZoom(steps), window, cx);
                }
                GestureAction::SwitchTab(direction) => {
                    cx.stop_propagation();
                    window.prevent_default();
                    this.dispatch(Command::GestureSwitchTab(direction), window, cx);
                }
                _ => {}
            }
        }))
    }

    pub(super) fn gesture_zoom(&mut self, steps: i32, cx: &mut Context<Self>) {
        let scale = zoomed_font_scale(self.shared.settings().clamped_editor_font_scale(), steps);
        self.shared.update_settings(|settings| {
            settings.editor_font_scale = scale;
        });
        self.shared.notify_all(cx);
        self.report(
            tf(
                "编辑区字号 {percent}%",
                &[("percent", ((scale * 100.).round() as i32).to_string())],
            ),
            cx,
        );
        cx.notify();
    }
}
