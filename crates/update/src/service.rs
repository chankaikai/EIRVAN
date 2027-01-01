//! Publisher-backend service endpoints beside account auth:
//! captcha, diagnostics upload, store submissions, FAQ lookup,
//! feedback FAQ suggestions and account deletion. All of them
//! are explicit user actions from settings — nothing here runs
//! on its own. Errors reuse [`AccountError`] so the server's own
//! human wording reaches the UI unchanged.

use crate::account::{AccountError, auth_request};
use crate::client::Feedback;

/// Diagnostics log cap the server accepts (256 KB).
pub const DIAGNOSTICS_LOG_LIMIT: usize = 256 * 1024;
/// Store submission payload cap, decoded (512 KB).
pub const STORE_PAYLOAD_LIMIT: usize = 512 * 1024;

/// One captcha challenge: the question to show plus the SVG the
/// server rendered for it. The client shows the question text
/// (native UI, no webview to render the SVG in).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Captcha {
    pub captcha_id: String,
    pub question: String,
    pub svg: String,
    pub expires_ms: u64,
}

/// Answer to a [`Captcha`], sent with the retried register/login.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CaptchaAnswer {
    pub captcha_id: String,
    pub captcha_answer: String,
}

/// One FAQ entry from `GET /faq` or a feedback suggestion.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Faq {
    pub id: u64,
    pub question: String,
    pub answer: String,
    pub keywords: String,
}

/// Feedback send result: FAQ entries the server matched to the
/// message, shown under the feedback box so common questions get
/// an instant answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FeedbackOutcome {
    pub faq_suggestions: Vec<Faq>,
}

/// Account deletion accepted: cooling-off length and when the
/// account is purged for good if not cancelled.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeleteAccountOutcome {
    pub cooling_days: u64,
    pub purge_after_ms: u64,
}

/// One approved store item from `GET /store/items?kind=`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoreItem {
    pub id: u64,
    pub kind: String,
    pub name: String,
    pub description: String,
    pub version: String,
    /// The approved submission payload, decoded from the
    /// server's `payload_b64` (theme package / plugin manifest
    /// JSON as submitted). Empty when the payload was missing,
    /// undecodable or over the store cap — such an item can be
    /// listed but never installed.
    pub payload: Vec<u8>,
}

fn text(value: &serde_json::Value, key: &str) -> String {
    value
        .get(key)
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn parse_captcha(value: &serde_json::Value) -> Captcha {
    Captcha {
        captcha_id: text(value, "captcha_id"),
        question: text(value, "question"),
        svg: text(value, "svg"),
        expires_ms: value
            .get("expires_ms")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0),
    }
}

/// Fetches a fresh captcha challenge (`POST /auth/captcha`).
/// Asked for only after the server answered `captcha_required`,
/// and again when the user taps refresh.
pub fn fetch_captcha(endpoint: &str) -> Result<Captcha, AccountError> {
    Ok(parse_captcha(&auth_request(
        endpoint,
        "POST",
        "/auth/captcha",
        "",
        None,
    )?))
}

fn parse_faq(value: &serde_json::Value) -> Faq {
    Faq {
        id: value
            .get("id")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0),
        question: text(value, "question"),
        answer: text(value, "answer"),
        keywords: text(value, "keywords"),
    }
}

fn parse_faq_list(value: Option<&serde_json::Value>) -> Vec<Faq> {
    value
        .and_then(serde_json::Value::as_array)
        .map(|items| items.iter().map(parse_faq).collect())
        .unwrap_or_default()
}

/// Percent-encodes a query value (unreserved set passes through).
fn encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Searches the publisher FAQ (`GET /faq?q=`). An empty query
/// lists whatever the server returns unfiltered.
pub fn fetch_faq(endpoint: &str, query: &str) -> Result<Vec<Faq>, AccountError> {
    let path = format!("/faq?q={}", encode_query(query.trim()));
    let value = auth_request(endpoint, "GET", &path, "", None)?;
    Ok(parse_faq_list(value.get("faqs")))
}

/// Sends feedback like [`crate::post_feedback`], but keeps the
/// server's `faq_suggestions` from the answer.
pub fn post_feedback_outcome(
    endpoint: &str,
    feedback: &Feedback,
) -> Result<FeedbackOutcome, AccountError> {
    let payload = serde_json::to_value(feedback).map_err(|_| AccountError {
        message: "请求组装失败".into(),
        devices: Vec::new(),
        account_banned: false,
        captcha_required: false,
    })?;
    let value = auth_request(endpoint, "POST", "/feedback", "", Some(&payload))?;
    Ok(FeedbackOutcome {
        faq_suggestions: parse_faq_list(value.get("faq_suggestions")),
    })
}

/// Redacts secrets from a diagnostics log before upload: bearer
/// tokens, `key=value` / `key: value` pairs for credential-ish
/// keys, and the user name inside home-directory paths. Document
/// content is never part of the log the caller builds; this is
/// the second line of defence for whatever a crash line quoted.
pub fn sanitize_diagnostics_log(log: &str) -> String {
    const SECRET_KEYS: [&str; 10] = [
        "token",
        "password",
        "passwd",
        "secret",
        "authorization",
        "cookie",
        "api_key",
        "apikey",
        "activation_code",
        "recovery_code",
    ];
    let mut out = String::with_capacity(log.len());
    for line in log.lines() {
        let mut cleaned = line.to_owned();
        // Bearer <token>
        if let Some(at) = cleaned.to_ascii_lowercase().find("bearer ") {
            let start = at + "bearer ".len();
            let end = cleaned[start..]
                .find(|c: char| c.is_whitespace() || c == '"' || c == '\'')
                .map_or(cleaned.len(), |offset| start + offset);
            cleaned.replace_range(start..end, "<redacted>");
        }
        for key in SECRET_KEYS {
            let lower = cleaned.to_ascii_lowercase();
            let mut search_from = 0;
            while let Some(found) = lower[search_from..].find(key) {
                let key_at = search_from + found;
                let after = key_at + key.len();
                let rest = &cleaned[after..];
                let trimmed = rest.trim_start_matches([' ', '\t', '"', '\'']);
                if let Some(value) = trimmed.strip_prefix(['=', ':']) {
                    let value = value.trim_start_matches([' ', '\t', '"', '\'']);
                    let value_start = cleaned.len() - value.len();
                    let value_end = value
                        .find(|c: char| {
                            c.is_whitespace() || c == '"' || c == '\'' || c == ',' || c == ';'
                        })
                        .map_or(cleaned.len(), |offset| value_start + offset);
                    if value_end > value_start {
                        cleaned.replace_range(value_start..value_end, "<redacted>");
                    }
                }
                search_from = after;
                if search_from >= cleaned.len() {
                    break;
                }
            }
        }
        // C:\Users\<name>\… and /home/<name>/… keep the shape,
        // drop the name.
        for marker in ["\\Users\\", "/home/"] {
            let mut search_from = 0;
            while let Some(found) = cleaned[search_from..].find(marker) {
                let name_start = search_from + found + marker.len();
                let separator = if marker.starts_with('\\') { '\\' } else { '/' };
                let name_end = cleaned[name_start..]
                    .find(separator)
                    .map_or(cleaned.len(), |offset| name_start + offset);
                if name_end > name_start {
                    cleaned.replace_range(name_start..name_end, "<user>");
                }
                search_from = name_start + "<user>".len();
                if search_from >= cleaned.len() {
                    break;
                }
            }
        }
        out.push_str(&cleaned);
        out.push('\n');
    }
    out
}

/// Keeps the newest `limit` bytes of `log`, starting at a char
/// boundary (and, when possible, at a line start).
pub fn truncate_log_tail(log: &str, limit: usize) -> &str {
    if log.len() <= limit {
        return log;
    }
    let mut start = log.len() - limit;
    while start < log.len() && !log.is_char_boundary(start) {
        start += 1;
    }
    match log[start..].find('\n') {
        Some(offset) if offset + 1 < limit / 2 => &log[start + offset + 1..],
        _ => &log[start..],
    }
}

/// Uploads one diagnostics bundle (`POST /diagnostics`): device
/// code, version, system description and the recent log. The log
/// is sanitized and tail-truncated to the server's 256 KB cap
/// here, whatever the caller handed in.
pub fn upload_diagnostics(
    endpoint: &str,
    device_code: &str,
    version: &str,
    system: &str,
    log: &str,
) -> Result<(), AccountError> {
    let cleaned = sanitize_diagnostics_log(log);
    let log = truncate_log_tail(&cleaned, DIAGNOSTICS_LOG_LIMIT);
    auth_request(
        endpoint,
        "POST",
        "/diagnostics",
        "",
        Some(&serde_json::json!({
            "device_code": device_code,
            "version": version,
            "system": system,
            "log": log,
        })),
    )
    .map(|_| ())
}

/// Standard base64 (with padding), hand-rolled so the update
/// crate needs no extra dependency for one payload field.
pub fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        out.push(TABLE[(b[0] >> 2) as usize] as char);
        out.push(TABLE[(((b[0] & 0x03) << 4) | (b[1] >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(((b[1] & 0x0f) << 2) | (b[2] >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(b[2] & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// Standard base64 decode (padding required, whitespace
/// ignored). `None` on any invalid character or length, so a
/// corrupt store payload is refused instead of half-decoded.
pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    fn value(byte: u8) -> Option<u32> {
        match byte {
            b'A'..=b'Z' => Some(u32::from(byte - b'A')),
            b'a'..=b'z' => Some(u32::from(byte - b'a') + 26),
            b'0'..=b'9' => Some(u32::from(byte - b'0') + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let clean: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.is_empty() || !clean.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(clean.len() / 4 * 3);
    for (index, chunk) in clean.chunks(4).enumerate() {
        let last = index == clean.len() / 4 - 1;
        let padding = chunk.iter().filter(|b| **b == b'=').count();
        if padding > 0 && (!last || padding > 2 || chunk[..4 - padding].contains(&b'=')) {
            return None;
        }
        let mut acc = 0u32;
        for (pos, byte) in chunk.iter().enumerate() {
            acc = (acc << 6)
                | if *byte == b'=' {
                    if pos < 4 - padding {
                        return None;
                    }
                    0
                } else {
                    value(*byte)?
                };
        }
        out.push((acc >> 16) as u8);
        if padding < 2 {
            out.push((acc >> 8) as u8);
        }
        if padding < 1 {
            out.push(acc as u8);
        }
    }
    Some(out)
}

/// Parses the `items` array of `GET /store/items`. Payloads are
/// decoded here and capped at the store limit; an item whose
/// payload does not decode keeps an empty payload (listed,
/// never installable) instead of failing the whole catalog.
fn parse_store_items(value: &serde_json::Value) -> Vec<StoreItem> {
    value
        .get("items")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| StoreItem {
                    id: item
                        .get("id")
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(0),
                    kind: text(item, "kind"),
                    name: text(item, "name"),
                    description: text(item, "description"),
                    version: text(item, "version"),
                    payload: item
                        .get("payload_b64")
                        .and_then(serde_json::Value::as_str)
                        .and_then(base64_decode)
                        .filter(|payload| payload.len() <= STORE_PAYLOAD_LIMIT)
                        .unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Submits a theme/plugin to the store review queue
/// (`POST /store/submit`, session token required). Payloads over
/// the server's 512 KB decoded cap are refused locally with a
/// plain message instead of a round trip.
pub fn submit_store_item(
    endpoint: &str,
    token: &str,
    kind: &str,
    name: &str,
    description: &str,
    version: &str,
    payload: &[u8],
) -> Result<(), AccountError> {
    let refuse = |message: String| AccountError {
        message,
        devices: Vec::new(),
        account_banned: false,
        captcha_required: false,
    };
    if kind != "theme" && kind != "plugin" {
        return Err(refuse("投稿类型只能是主题或插件".into()));
    }
    if payload.len() > STORE_PAYLOAD_LIMIT {
        return Err(refuse(format!(
            "投稿内容 {} KB，超过上限 512 KB，精简后再投",
            payload.len().div_ceil(1024)
        )));
    }
    auth_request(
        endpoint,
        "POST",
        "/store/submit",
        token,
        Some(&serde_json::json!({
            "kind": kind,
            "name": name,
            "description": description,
            "version": version,
            "payload_b64": base64_encode(payload),
        })),
    )
    .map(|_| ())
}

/// Lists approved store items (`GET /store/items?kind=`).
pub fn fetch_store_items(endpoint: &str, kind: &str) -> Result<Vec<StoreItem>, AccountError> {
    let path = format!("/store/items?kind={}", encode_query(kind));
    let value = auth_request(endpoint, "GET", &path, "", None)?;
    Ok(parse_store_items(&value))
}

/// Starts account deletion (`POST /auth/delete-account`): the
/// account enters its cooling-off period and is purged after it
/// unless [`cancel_delete_account`] is called in time.
pub fn delete_account(
    endpoint: &str,
    token: &str,
    password: &str,
) -> Result<DeleteAccountOutcome, AccountError> {
    let value = auth_request(
        endpoint,
        "POST",
        "/auth/delete-account",
        token,
        Some(&serde_json::json!({ "password": password })),
    )?;
    Ok(DeleteAccountOutcome {
        cooling_days: value
            .get("cooling_days")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0),
        purge_after_ms: value
            .get("purge_after_ms")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0),
    })
}

/// Cancels a pending account deletion (`POST /auth/cancel-delete`).
pub fn cancel_delete_account(endpoint: &str, token: &str) -> Result<(), AccountError> {
    auth_request(endpoint, "POST", "/auth/cancel-delete", token, None).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_captcha_faq_and_suggestions() {
        let captcha = parse_captcha(&serde_json::json!({
            "captcha_id": "c1", "question": "3 + 4 = ?",
            "svg": "<svg/>", "expires_ms": 123,
        }));
        assert_eq!(captcha.captcha_id, "c1");
        assert_eq!(captcha.question, "3 + 4 = ?");
        assert_eq!(captcha.expires_ms, 123);

        let faqs = parse_faq_list(Some(&serde_json::json!([
            {"id": 1, "question": "怎么激活", "answer": "设置里粘贴激活码",
             "keywords": "激活 激活码"},
            {"id": 2, "question": "q2"},
        ])));
        assert_eq!(faqs.len(), 2);
        assert_eq!(faqs[0].answer, "设置里粘贴激活码");
        assert_eq!(faqs[1].answer, "");
        assert!(parse_faq_list(None).is_empty());
        assert_eq!(
            encode_query("激活 码&x=1"),
            "%E6%BF%80%E6%B4%BB%20%E7%A0%81%26x%3D1"
        );
    }

    #[test]
    fn base64_matches_rfc4648_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foob"), "Zm9vYg==");
        assert_eq!(base64_encode(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64_encode(&[0xff, 0x00, 0xfe]), "/wD+");
        // Decode is the exact inverse; corrupt input is refused.
        for raw in [
            &b""[..],
            b"f",
            b"fo",
            b"foo",
            b"foobar",
            &[0xff, 0x00, 0xfe],
        ] {
            if raw.is_empty() {
                assert_eq!(base64_decode(""), None);
            } else {
                assert_eq!(base64_decode(&base64_encode(raw)).as_deref(), Some(raw));
            }
        }
        assert_eq!(base64_decode("Zm9v Yg==").as_deref(), Some(&b"foob"[..]));
        assert_eq!(base64_decode("Zm9"), None);
        assert_eq!(base64_decode("Zm$v"), None);
        assert_eq!(base64_decode("Zg==Zg=="), None);
        // Approved store items carry their payload decoded; a
        // corrupt payload lists with an empty (uninstallable) one.
        let items = parse_store_items(&serde_json::json!({"items": [
            {"id": 3, "kind": "theme", "name": "薄荷", "description": "d",
             "version": "1.0", "payload_b64": base64_encode(b"{\"id\":\"mint\"}")},
            {"id": 4, "kind": "theme", "name": "坏包", "payload_b64": "!!!"},
        ]}));
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].payload, b"{\"id\":\"mint\"}");
        assert!(items[1].payload.is_empty());
    }

    #[test]
    fn diagnostics_log_is_sanitized_and_truncated() {
        let log = "boot ok\nAuthorization: Bearer abc.def.ghi\n\
                   token=xyz password: hunter2 activation_code = AAAA-BBBB\n\
                   path C:\\Users\\zhangsan\\Documents\\a.md\n\
                   home /home/lisi/notes/b.md\n";
        let cleaned = sanitize_diagnostics_log(log);
        assert!(!cleaned.contains("abc.def.ghi"), "{cleaned}");
        assert!(!cleaned.contains("xyz"), "{cleaned}");
        assert!(!cleaned.contains("hunter2"), "{cleaned}");
        assert!(!cleaned.contains("AAAA-BBBB"), "{cleaned}");
        assert!(!cleaned.contains("zhangsan"), "{cleaned}");
        assert!(!cleaned.contains("lisi"), "{cleaned}");
        assert!(cleaned.contains("boot ok"));
        assert!(cleaned.contains("<redacted>"));

        let big = "行".repeat(200_000);
        let tail = truncate_log_tail(&big, DIAGNOSTICS_LOG_LIMIT);
        assert!(tail.len() <= DIAGNOSTICS_LOG_LIMIT);
        assert!(tail.chars().all(|c| c == '行'));
        assert_eq!(truncate_log_tail("short", 10), "short");
    }

    #[test]
    fn store_submit_refuses_oversize_and_bad_kind_locally() {
        let big = vec![0u8; STORE_PAYLOAD_LIMIT + 1];
        let err = submit_store_item("https://example.com", "t", "theme", "n", "d", "1", &big)
            .unwrap_err();
        assert!(err.message.contains("512 KB"), "{}", err.message);
        let err =
            submit_store_item("https://example.com", "t", "font", "n", "d", "1", b"x").unwrap_err();
        assert!(err.message.contains("主题或插件"));
    }
}
