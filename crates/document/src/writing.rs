//! Writing tools pure logic: document template library, full-text
//! search matches with highlight segments, recent-edits list, AI
//! continue/polish request building + response parsing
//! (OpenAI-compatible chat completions, user's own API key), split
//! compare line diff, and touchpad gesture classification. No IO,
//! no UI, no network here — the editor module owns those.

use serde::{Deserialize, Serialize};

// ---- Template library （模板库） ----

/// One built-in document template. `body` may carry `{{title}}` and
/// `{{date}}` placeholders, filled by [`render_template`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DocTemplate {
    pub id: &'static str,
    pub title: &'static str,
    pub category: &'static str,
    pub body: &'static str,
}

pub const BUILTIN_TEMPLATES: &[DocTemplate] = &[
    DocTemplate {
        id: "blank",
        title: "空白文档",
        category: "通用",
        body: "# {{title}}\n\n",
    },
    DocTemplate {
        id: "daily",
        title: "日记",
        category: "通用",
        body: "# {{date}} 日记\n\n## 今天做了什么\n\n- \n\n## 想法\n\n\n## 明天计划\n\n- [ ] \n",
    },
    DocTemplate {
        id: "weekly",
        title: "周报",
        category: "工作",
        body: "# 周报 {{date}}\n\n## 本周完成\n\n- \n\n## 遇到的问题\n\n- \n\n## 下周计划\n\n- [ ] \n",
    },
    DocTemplate {
        id: "meeting",
        title: "会议记录",
        category: "工作",
        body: "# 会议记录 {{date}}\n\n- 主题：\n- 参会人：\n\n## 讨论要点\n\n- \n\n## 决定\n\n- \n\n## 待办\n\n- [ ] 负责人： 截止：\n",
    },
    DocTemplate {
        id: "project",
        title: "项目计划",
        category: "工作",
        body: "# {{title}}\n\n## 目标\n\n\n## 范围\n\n- 做：\n- 不做：\n\n## 里程碑\n\n| 阶段 | 内容 | 截止 |\n| --- | --- | --- |\n| 一 |  |  |\n\n## 风险\n\n- \n",
    },
    DocTemplate {
        id: "reading",
        title: "读书笔记",
        category: "学习",
        body: "# 《{{title}}》读书笔记\n\n- 作者：\n- 开始日期：{{date}}\n\n## 摘抄\n\n> \n\n## 我的理解\n\n\n## 疑问\n\n- \n",
    },
    DocTemplate {
        id: "course",
        title: "课程笔记",
        category: "学习",
        body: "# {{title}}\n\n日期：{{date}}\n\n## 要点\n\n- \n\n## 例题\n\n\n## 课后复习\n\n- [ ] \n",
    },
    DocTemplate {
        id: "experiment",
        title: "实验报告",
        category: "学习",
        body: "# {{title}}\n\n日期：{{date}}\n\n## 实验目的\n\n\n## 实验环境\n\n- \n\n## 实验步骤\n\n1. \n\n## 结果与分析\n\n\n## 结论\n\n",
    },
    DocTemplate {
        id: "article",
        title: "文章草稿",
        category: "写作",
        body: "# {{title}}\n\n> 一句话概括：\n\n## 开头\n\n\n## 正文\n\n\n## 结尾\n\n",
    },
    DocTemplate {
        id: "todo",
        title: "待办清单",
        category: "通用",
        body: "# 待办 {{date}}\n\n## 今天\n\n- [ ] \n\n## 本周\n\n- [ ] \n\n## 以后\n\n- [ ] \n",
    },
];

/// Fills `{{title}}` / `{{date}}` placeholders; unknown placeholders
/// stay as written so a user template never loses text silently.
pub fn render_template(body: &str, title: &str, date: &str) -> String {
    body.replace("{{title}}", title).replace("{{date}}", date)
}

// ---- Full-text search （全文搜索高亮） ----

/// One match: byte range in the searched text, 1-based line number,
/// and the snippet split into (text, is_match) segments so the UI
/// can paint the matched part highlighted without re-searching.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchMatch {
    pub start: usize,
    pub end: usize,
    pub line: usize,
    pub segments: Vec<(String, bool)>,
}

pub const MAX_MATCHES_PER_DOC: usize = 200;

/// Case-insensitive (Unicode lowercase) substring matches, capped.
/// Byte offsets always land on char boundaries of the original text:
/// lowercasing can change byte lengths (e.g. 'İ'), so matches are
/// found on a char-by-char folded copy that remembers, for every
/// folded byte, the original byte it came from.
pub fn find_matches(text: &str, query: &str) -> Vec<SearchMatch> {
    let query = query.trim();
    if query.is_empty() {
        return Vec::new();
    }
    let needle: String = query.chars().flat_map(char::to_lowercase).collect();
    if needle.is_empty() {
        return Vec::new();
    }
    // Folded text + map folded byte -> original byte (start), and
    // folded byte end -> original byte end via the next char start.
    let mut folded = String::with_capacity(text.len());
    let mut origin: Vec<usize> = Vec::with_capacity(text.len());
    for (at, ch) in text.char_indices() {
        for lower in ch.to_lowercase() {
            let before = folded.len();
            folded.push(lower);
            for _ in before..folded.len() {
                origin.push(at);
            }
        }
    }
    origin.push(text.len());
    let mut matches = Vec::new();
    let mut from = 0usize;
    while matches.len() < MAX_MATCHES_PER_DOC {
        let Some(hit) = folded[from..].find(&needle) else {
            break;
        };
        let folded_start = from + hit;
        let folded_end = folded_start + needle.len();
        let start = origin[folded_start];
        // Original end: start of the char after the last matched
        // original char.
        let last_origin = origin[folded_end - 1];
        let end = text[last_origin..]
            .chars()
            .next()
            .map(|ch| last_origin + ch.len_utf8())
            .unwrap_or(text.len());
        let line = text[..start].matches('\n').count() + 1;
        matches.push(SearchMatch {
            start,
            end,
            line,
            segments: snippet_segments(text, start, end),
        });
        from = folded_end.max(folded_start + 1);
    }
    matches
}

/// Snippet around a match: up to ~18 chars before and ~24 after,
/// whitespace flattened, split at the match for highlighting.
fn snippet_segments(text: &str, start: usize, end: usize) -> Vec<(String, bool)> {
    let win_start = text[..start]
        .char_indices()
        .rev()
        .nth(17)
        .map(|(index, _)| index)
        .unwrap_or(0);
    let win_end = text[end..]
        .char_indices()
        .nth(24)
        .map(|(index, _)| end + index)
        .unwrap_or(text.len());
    let flat = |slice: &str| -> String {
        slice
            .chars()
            .map(|c| if c.is_whitespace() { ' ' } else { c })
            .collect()
    };
    let mut segments = Vec::new();
    let before = flat(&text[win_start..start]);
    if !before.trim().is_empty() {
        segments.push((before, false));
    }
    segments.push((flat(&text[start..end]), true));
    let after = flat(&text[end..win_end]);
    if !after.trim().is_empty() {
        segments.push((after, false));
    }
    segments
}

// ---- Recent edits （最近编辑） ----

/// One recently edited document, persisted in settings (path +
/// last edit/save/open time as Unix seconds).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentEdit {
    pub path: String,
    pub at: i64,
}

pub const RECENT_EDITS_CAP: usize = 30;

/// Records `path` as most recent (deduplicated, capped, newest
/// first). Pure so the settings list logic is testable headlessly.
pub fn push_recent(list: &mut Vec<RecentEdit>, path: &str, at: i64) {
    if path.is_empty() {
        return;
    }
    list.retain(|entry| entry.path != path);
    list.insert(
        0,
        RecentEdit {
            path: path.to_owned(),
            at,
        },
    );
    list.truncate(RECENT_EDITS_CAP);
}

// ---- AI continue / polish (AI 续写/润色） ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiMode {
    Continue,
    Polish,
}

/// Context sent to the model is bounded: continue uses the tail of
/// the text before the cursor, polish uses the selection (or the
/// whole document when nothing is selected), both capped so a huge
/// document cannot blow up the request or the user's bill.
pub const AI_CONTEXT_CHARS: usize = 4000;

pub fn ai_prompt(mode: AiMode, before_cursor: &str, selection: &str) -> (String, String) {
    ai_prompt_with(
        mode,
        before_cursor,
        selection,
        selection,
        AiSendScope::Smart,
        AI_CONTEXT_CHARS,
    )
}

/// Which text a request sends (settings「发送范围」).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiSendScope {
    /// Continue: tail before the cursor. Polish: the selection,
    /// or the whole document when nothing is selected.
    Smart,
    /// Only the selected text, both modes.
    SelectionOnly,
    /// The whole document, both modes (still context-capped).
    WholeDocument,
}

impl AiSendScope {
    pub fn from_setting(value: u8) -> Self {
        match value {
            1 => AiSendScope::SelectionOnly,
            2 => AiSendScope::WholeDocument,
            _ => AiSendScope::Smart,
        }
    }

    pub fn to_setting(self) -> u8 {
        match self {
            AiSendScope::Smart => 0,
            AiSendScope::SelectionOnly => 1,
            AiSendScope::WholeDocument => 2,
        }
    }
}

pub fn clamp_ai_context_chars(value: u32) -> usize {
    (value as usize).clamp(500, 128_000)
}

pub fn clamp_ai_temperature(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0., 2.)
    } else {
        0.7
    }
}

pub fn clamp_ai_timeout_secs(value: u32) -> u64 {
    u64::from(value.clamp(5, 600))
}

fn tail_chars(text: &str, cap: usize) -> String {
    text.chars()
        .rev()
        .take(cap)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
}

fn head_chars(text: &str, cap: usize) -> String {
    text.chars().take(cap).collect()
}

/// Prompt for the detailed AI settings: `context_chars` caps what
/// leaves the machine (polish gets twice the cap, as before, so a
/// selected passage is not cut mid-sentence at the default), and
/// `scope` decides which text that is. An empty user text means
/// the chosen scope has nothing to send; the UI says so in words
/// instead of firing an empty request.
pub fn ai_prompt_with(
    mode: AiMode,
    before_cursor: &str,
    selection: &str,
    whole: &str,
    scope: AiSendScope,
    context_chars: usize,
) -> (String, String) {
    let context = context_chars.clamp(500, 128_000);
    match mode {
        AiMode::Continue => {
            let body = match scope {
                AiSendScope::Smart => tail_chars(before_cursor, context),
                AiSendScope::SelectionOnly => head_chars(selection, context),
                AiSendScope::WholeDocument => tail_chars(whole, context),
            };
            (
                "你是一个写作助手。用户会给你一篇 Markdown 文档已有的内容，\
                 请顺着往下续写，保持同样的语言、语气和 Markdown 格式。\
                 只输出续写的新内容，不要重复已有内容，不要解释。"
                    .to_owned(),
                body,
            )
        }
        AiMode::Polish => {
            let source = match scope {
                AiSendScope::Smart if selection.trim().is_empty() => whole,
                AiSendScope::Smart | AiSendScope::SelectionOnly => selection,
                AiSendScope::WholeDocument => whole,
            };
            (
                "你是一个文字润色助手。把用户给的文字润色得更通顺自然，\
                 保持原意、语言和 Markdown 格式不变，不增删观点。\
                 只输出润色后的全文，不要解释。"
                    .to_owned(),
                head_chars(source, context * 2),
            )
        }
    }
}

/// One preset provider (settings「服务商」): picking it fills the
/// endpoint and a sensible default model; both stay editable, and
/// `custom` clears nothing. `key_optional` is the local-server
/// case (Ollama accepts any key, including none).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AiProvider {
    pub id: &'static str,
    pub name: &'static str,
    pub endpoint: &'static str,
    pub model: &'static str,
    pub key_optional: bool,
}

pub const AI_PROVIDERS: &[AiProvider] = &[
    AiProvider {
        id: "openai",
        name: "OpenAI",
        endpoint: "https://api.openai.com/v1",
        model: "gpt-4o-mini",
        key_optional: false,
    },
    AiProvider {
        id: "deepseek",
        name: "DeepSeek",
        endpoint: "https://api.deepseek.com",
        model: "deepseek-chat",
        key_optional: false,
    },
    AiProvider {
        id: "qwen",
        name: "通义千问",
        endpoint: "https://dashscope.aliyuncs.com/compatible-mode/v1",
        model: "qwen-plus",
        key_optional: false,
    },
    AiProvider {
        id: "moonshot",
        name: "Moonshot（Kimi）",
        endpoint: "https://api.moonshot.cn/v1",
        model: "moonshot-v1-8k",
        key_optional: false,
    },
    AiProvider {
        id: "zhipu",
        name: "智谱 GLM",
        endpoint: "https://open.bigmodel.cn/api/paas/v4",
        model: "glm-4-flash",
        key_optional: false,
    },
    AiProvider {
        id: "ollama",
        name: "Ollama（本地）",
        endpoint: "http://localhost:11434/v1",
        model: "llama3.1",
        key_optional: true,
    },
    AiProvider {
        id: "custom",
        name: "自定义",
        endpoint: "",
        model: "",
        key_optional: false,
    },
];

pub fn ai_provider(id: &str) -> Option<&'static AiProvider> {
    AI_PROVIDERS.iter().find(|provider| provider.id == id)
}

/// Whether a key must be filled before sending: local servers
/// (Ollama preset, or any localhost endpoint) work without one.
pub fn ai_key_required(provider_id: &str, endpoint: &str) -> bool {
    if ai_provider(provider_id).is_some_and(|provider| provider.key_optional) {
        return false;
    }
    let lower = endpoint.trim().to_ascii_lowercase();
    !(lower.starts_with("http://localhost")
        || lower.starts_with("http://127.0.0.1")
        || lower.starts_with("https://localhost"))
}

/// Normalizes a user-typed endpoint to the chat-completions URL:
/// accepts a bare host/base (`https://api.example.com/v1`) or the
/// full `.../chat/completions` URL. Only http/https; plain http is
/// allowed (local model servers) but the UI warns the key travels
/// unencrypted there.
pub fn ai_endpoint_url(raw: &str) -> Result<String, String> {
    let raw = raw.trim().trim_end_matches('/');
    if raw.is_empty() {
        return Err("empty".to_owned());
    }
    if !(raw.starts_with("https://") || raw.starts_with("http://")) {
        return Err("scheme".to_owned());
    }
    if raw.contains(char::is_whitespace) || raw.contains('@') {
        return Err("invalid".to_owned());
    }
    if raw.ends_with("/chat/completions") {
        Ok(raw.to_owned())
    } else {
        Ok(format!("{raw}/chat/completions"))
    }
}

/// OpenAI-compatible chat-completions request body as JSON text.
pub fn ai_request_body(model: &str, system: &str, user: &str) -> String {
    serde_json::json!({
        "model": model,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user},
        ],
        "stream": false,
    })
    .to_string()
}

/// Extracts the assistant text from a chat-completions response;
/// surfaces the provider's error message when there is one.
pub fn ai_parse_response(body: &str) -> Result<String, String> {
    let value: serde_json::Value = serde_json::from_str(body).map_err(|_| "bad_json".to_owned())?;
    if let Some(message) = value
        .get("error")
        .and_then(|error| error.get("message"))
        .and_then(|message| message.as_str())
    {
        return Err(message.to_owned());
    }
    value
        .get("choices")
        .and_then(|choices| choices.get(0))
        .and_then(|choice| choice.get("message"))
        .and_then(|message| message.get("content"))
        .and_then(|content| content.as_str())
        .map(|content| content.trim().to_owned())
        .filter(|content| !content.is_empty())
        .ok_or_else(|| "empty".to_owned())
}

/// Request body with the detailed settings (temperature +
/// streaming). `ai_request_body` stays the plain default shape.
pub fn ai_request_body_ex(
    model: &str,
    system: &str,
    user: &str,
    temperature: f32,
    stream: bool,
) -> String {
    serde_json::json!({
        "model": model,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user},
        ],
        "temperature": clamp_ai_temperature(temperature),
        "stream": stream,
    })
    .to_string()
}

/// One server-sent-event line of a streaming reply: `Some(Ok)`
/// is a text delta to append, `Some(Err)` the provider error,
/// `None` is keep-alive / `[DONE]` / a line with no content.
pub fn ai_parse_stream_line(line: &str) -> Option<Result<String, String>> {
    let data = line.trim().strip_prefix("data:")?.trim();
    if data.is_empty() || data == "[DONE]" {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(data).ok()?;
    if let Some(message) = value
        .get("error")
        .and_then(|error| error.get("message"))
        .and_then(|message| message.as_str())
    {
        return Some(Err(message.to_owned()));
    }
    value
        .get("choices")
        .and_then(|choices| choices.get(0))
        .and_then(|choice| choice.get("delta"))
        .and_then(|delta| delta.get("content"))
        .and_then(|content| content.as_str())
        .filter(|content| !content.is_empty())
        .map(|content| Ok(content.to_owned()))
}

/// Human words for a failed AI request (the UI translates the
/// returned key and appends the provider detail). `status` is 0
/// for a transport failure, where `detail` is the raw error text
/// and only its shape is classified — never echoed as the headline.
pub fn ai_error_human(status: u16, detail: &str) -> &'static str {
    match status {
        401 | 403 => "API key 不对或没权限：检查 key 有没有填错、账户有没有开通这个模型",
        404 => "接口地址或模型名不对：检查地址是不是服务商的兼容接口、模型名有没有写错",
        408 => "等太久了：服务商没及时回复，可以把超时调大或稍后再试",
        429 => "请求太频繁或额度用完了：等一会儿再试，或去服务商后台看额度",
        400 => "请求被服务商拒绝：多半是模型名或参数不对，看看下面的原文",
        500..=599 => "服务商那边出错了：不是你的设置问题，稍后再试",
        0 => {
            let lower = detail.to_ascii_lowercase();
            if lower.contains("timed out") || lower.contains("timeout") {
                "连接超时：网络慢或服务商没响应，可以把超时调大再试"
            } else if lower.contains("dns")
                || lower.contains("resolve")
                || lower.contains("name or service")
            {
                "找不到这个接口地址：检查地址拼写和网络连接"
            } else if lower.contains("connection refused") || lower.contains("connect") {
                "连不上接口：本地模型先确认服务已经启动，远程接口检查网络和代理"
            } else if lower.contains("tls")
                || lower.contains("certificate")
                || lower.contains("ssl")
            {
                "加密连接没谈成：地址可能不是 https 接口，或证书有问题"
            } else {
                "请求没发出去：检查网络和接口地址，再试一次"
            }
        }
        _ => "AI 请求失败：看看下面的原文，或换个模型再试",
    }
}

// ---- Split compare （分屏对照） ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffKind {
    Same,
    OnlyLeft,
    OnlyRight,
}

/// One aligned row of the side-by-side compare: left line, right
/// line (either may be empty on an insertion/deletion row).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffRow {
    pub kind: DiffKind,
    pub left: String,
    pub right: String,
}

pub const DIFF_ROW_CAP: usize = 4000;

/// Line diff aligned for two-column display. Uses `similar`'s
/// Myers diff; very large inputs are capped (the UI says so).
pub fn diff_lines(left: &str, right: &str) -> Vec<DiffRow> {
    let diff = similar::TextDiff::from_lines(left, right);
    let mut rows = Vec::new();
    for change in diff.iter_all_changes() {
        if rows.len() >= DIFF_ROW_CAP {
            break;
        }
        let line = change.value().trim_end_matches(['\n', '\r']).to_owned();
        rows.push(match change.tag() {
            similar::ChangeTag::Equal => DiffRow {
                kind: DiffKind::Same,
                left: line.clone(),
                right: line,
            },
            similar::ChangeTag::Delete => DiffRow {
                kind: DiffKind::OnlyLeft,
                left: line,
                right: String::new(),
            },
            similar::ChangeTag::Insert => DiffRow {
                kind: DiffKind::OnlyRight,
                left: String::new(),
                right: line,
            },
        });
    }
    rows
}

// ---- Touchpad gestures （触控板手势） ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GestureAction {
    /// Pinch (Windows reports it as Ctrl+wheel): signed steps,
    /// positive = pinch out / wheel up = bigger.
    Zoom(i32),
    /// Two-finger horizontal swipe accumulated past the threshold:
    /// +1 = next tab, -1 = previous tab.
    SwitchTab(i32),
    /// Ordinary scroll: leave it to the editor.
    Scroll,
}

/// Horizontal pixels a two-finger swipe must accumulate before it
/// switches tabs, so slow horizontal scrolling in wide code lines
/// does not flip tabs by accident.
pub const SWIPE_TAB_THRESHOLD: f32 = 120.;

/// Classifies one scroll event. `delta_x`/`delta_y` are pixels
/// (line deltas are converted by the caller), `accumulated_x` is
/// the running horizontal total since the last tab switch; returns
/// the action and the new accumulator.
pub fn classify_gesture(
    ctrl: bool,
    delta_x: f32,
    delta_y: f32,
    accumulated_x: f32,
) -> (GestureAction, f32) {
    if ctrl {
        // Pinch / Ctrl+wheel: every ~50px (or a line notch the
        // caller scaled to 50px) is one zoom step.
        let steps = (delta_y / 50.).round() as i32;
        let steps = if steps == 0 && delta_y != 0. {
            delta_y.signum() as i32
        } else {
            steps
        };
        return (GestureAction::Zoom(steps.clamp(-3, 3)), 0.);
    }
    // Horizontal-dominant two-finger swipe.
    if delta_x.abs() > delta_y.abs() * 1.5 && delta_x.abs() > 1. {
        let total = accumulated_x + delta_x;
        if total <= -SWIPE_TAB_THRESHOLD {
            // Swipe left (content moves left) = next tab, like
            // browser/Explorer tab swiping.
            return (GestureAction::SwitchTab(1), 0.);
        }
        if total >= SWIPE_TAB_THRESHOLD {
            return (GestureAction::SwitchTab(-1), 0.);
        }
        return (GestureAction::Scroll, total);
    }
    (GestureAction::Scroll, 0.)
}

/// Editor font scale after pinch steps, bounded and NaN-proof.
pub fn zoomed_font_scale(scale: f32, steps: i32) -> f32 {
    let scale = if scale.is_finite() { scale } else { 1. };
    (scale * 1.1f32.powi(steps)).clamp(0.7, 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_render_placeholders() {
        assert!(BUILTIN_TEMPLATES.len() >= 8);
        let mut ids: Vec<_> = BUILTIN_TEMPLATES.iter().map(|t| t.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), BUILTIN_TEMPLATES.len());
        assert_eq!(
            render_template("# {{title}} {{date}} {{other}}", "周报", "2026-12-31"),
            "# 周报 2026-12-31 {{other}}"
        );
    }

    #[test]
    fn search_matches_case_insensitive_with_segments() {
        let text = "Hello 世界\nhello again HELLO";
        let matches = find_matches(text, "hello");
        assert_eq!(matches.len(), 3);
        assert_eq!(matches[0].line, 1);
        assert_eq!(matches[1].line, 2);
        assert_eq!(&text[matches[2].start..matches[2].end], "HELLO");
        let highlighted: Vec<_> = matches[0]
            .segments
            .iter()
            .filter(|(_, is_match)| *is_match)
            .map(|(text, _)| text.as_str())
            .collect();
        assert_eq!(highlighted, vec!["Hello"]);
        assert!(find_matches(text, "  ").is_empty());
        assert!(find_matches(text, "不存在").is_empty());
    }

    #[test]
    fn search_offsets_survive_length_changing_lowercase() {
        // 'İ' lowercases to two chars; offsets must stay original.
        let text = "aİb needle";
        let matches = find_matches(text, "needle");
        assert_eq!(matches.len(), 1);
        assert_eq!(&text[matches[0].start..matches[0].end], "needle");
    }

    #[test]
    fn recent_list_dedups_and_caps() {
        let mut list = Vec::new();
        push_recent(&mut list, "a.md", 1);
        push_recent(&mut list, "b.md", 2);
        push_recent(&mut list, "a.md", 3);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].path, "a.md");
        assert_eq!(list[0].at, 3);
        for i in 0..50 {
            push_recent(&mut list, &format!("f{i}.md"), i);
        }
        assert_eq!(list.len(), RECENT_EDITS_CAP);
        push_recent(&mut list, "", 99);
        assert_eq!(list.len(), RECENT_EDITS_CAP);
    }

    #[test]
    fn ai_endpoint_and_response_parsing() {
        assert_eq!(
            ai_endpoint_url("https://api.example.com/v1/").unwrap(),
            "https://api.example.com/v1/chat/completions"
        );
        assert_eq!(
            ai_endpoint_url("http://localhost:11434/v1/chat/completions").unwrap(),
            "http://localhost:11434/v1/chat/completions"
        );
        assert!(ai_endpoint_url("api.example.com").is_err());
        assert!(ai_endpoint_url("https://user:pw@api.example.com").is_err());
        assert!(ai_endpoint_url("").is_err());
        let body = ai_request_body("m1", "sys", "hi \"there\"");
        let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(parsed["model"], "m1");
        assert_eq!(parsed["messages"][1]["content"], "hi \"there\"");
        assert_eq!(
            ai_parse_response(r#"{"choices":[{"message":{"content":" 续写结果 "}}]}"#).unwrap(),
            "续写结果"
        );
        assert_eq!(
            ai_parse_response(r#"{"error":{"message":"bad key"}}"#).unwrap_err(),
            "bad key"
        );
        assert!(ai_parse_response("not json").is_err());
        assert!(ai_parse_response(r#"{"choices":[]}"#).is_err());
    }

    #[test]
    fn ai_prompt_bounds_context() {
        let long = "字".repeat(AI_CONTEXT_CHARS + 500);
        let (_, user) = ai_prompt(AiMode::Continue, &long, "");
        assert_eq!(user.chars().count(), AI_CONTEXT_CHARS);
        let (system, user) = ai_prompt(AiMode::Polish, "", "原文");
        assert!(system.contains("润色"));
        assert_eq!(user, "原文");
    }

    #[test]
    fn ai_providers_scopes_and_clamps() {
        assert_eq!(ai_provider("deepseek").unwrap().model, "deepseek-chat");
        assert!(ai_provider("nope").is_none());
        assert!(!ai_key_required("ollama", "http://localhost:11434/v1"));
        assert!(!ai_key_required("custom", "http://127.0.0.1:11434/v1"));
        assert!(ai_key_required("openai", "https://api.openai.com/v1"));
        assert_eq!(clamp_ai_context_chars(10), 500);
        assert_eq!(clamp_ai_context_chars(999_999), 128_000);
        assert_eq!(clamp_ai_temperature(f32::NAN), 0.7);
        assert_eq!(clamp_ai_temperature(9.), 2.);
        assert_eq!(clamp_ai_timeout_secs(1), 5);
        let whole = "全文内容";
        let (_, user) = ai_prompt_with(
            AiMode::Continue,
            "光标前",
            "选中",
            whole,
            AiSendScope::SelectionOnly,
            4000,
        );
        assert_eq!(user, "选中");
        let (_, user) = ai_prompt_with(AiMode::Polish, "", "", whole, AiSendScope::Smart, 4000);
        assert_eq!(user, whole);
        let (_, user) = ai_prompt_with(
            AiMode::Polish,
            "",
            "",
            whole,
            AiSendScope::SelectionOnly,
            4000,
        );
        assert!(user.is_empty());
        let long = "字".repeat(2000);
        let (_, user) = ai_prompt_with(AiMode::Continue, &long, "", &long, AiSendScope::Smart, 500);
        assert_eq!(user.chars().count(), 500);
    }

    #[test]
    fn ai_stream_lines_and_human_errors() {
        assert_eq!(
            ai_parse_stream_line(r#"data: {"choices":[{"delta":{"content":"你"}}]}"#),
            Some(Ok("你".to_owned()))
        );
        assert_eq!(ai_parse_stream_line("data: [DONE]"), None);
        assert_eq!(ai_parse_stream_line(": keep-alive"), None);
        assert_eq!(
            ai_parse_stream_line(r#"data: {"error":{"message":"bad key"}}"#),
            Some(Err("bad key".to_owned()))
        );
        assert!(ai_error_human(401, "").contains("API key"));
        assert!(ai_error_human(429, "").contains("额度"));
        assert!(ai_error_human(0, "connection refused").contains("连不上"));
        let body = ai_request_body_ex("m", "s", "u", 0.2, true);
        let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(parsed["stream"], true);
        assert!((parsed["temperature"].as_f64().unwrap() - 0.2).abs() < 0.001);
    }

    #[test]
    fn diff_aligns_rows() {
        let rows = diff_lines("a\nb\nc\n", "a\nx\nc\nd\n");
        assert!(
            rows.iter()
                .any(|r| r.kind == DiffKind::Same && r.left == "a")
        );
        assert!(
            rows.iter()
                .any(|r| r.kind == DiffKind::OnlyLeft && r.left == "b")
        );
        assert!(
            rows.iter()
                .any(|r| r.kind == DiffKind::OnlyRight && r.right == "x")
        );
        assert!(
            rows.iter()
                .any(|r| r.kind == DiffKind::OnlyRight && r.right == "d")
        );
    }

    #[test]
    fn gestures_classify() {
        assert_eq!(
            classify_gesture(true, 0., 50., 0.).0,
            GestureAction::Zoom(1)
        );
        assert_eq!(
            classify_gesture(true, 0., -120., 0.).0,
            GestureAction::Zoom(-2)
        );
        assert_eq!(
            classify_gesture(false, 0., -80., 0.).0,
            GestureAction::Scroll
        );
        // Horizontal swipe accumulates, then switches once.
        let (action, acc) = classify_gesture(false, -60., 2., 0.);
        assert_eq!(action, GestureAction::Scroll);
        let (action, acc) = classify_gesture(false, -70., 2., acc);
        assert_eq!(action, GestureAction::SwitchTab(1));
        assert_eq!(acc, 0.);
        // Vertical scroll resets the accumulator.
        let (_, acc) = classify_gesture(false, -60., 2., 0.);
        let (_, acc) = classify_gesture(false, 1., -90., acc);
        assert_eq!(acc, 0.);
        assert!((zoomed_font_scale(1., 1) - 1.1).abs() < 0.001);
        assert_eq!(zoomed_font_scale(2., 5), 2.0);
        assert_eq!(zoomed_font_scale(f32::NAN, 0), 1.0);
    }
}
