//! Account register/login against the publisher backend
//! (Cloudflare Worker in the private repository, `/auth/*`). No email
//! verification (no domain yet): registration returns a one-time
//! recovery code for password reset. The session token is kept
//! in the update `State` file under the user profile — the same
//! trust level as the stored activation code; the server only
//! stores its hash. Not logging in never affects activation
//! codes or basic features.

use std::io::Read as _;
use std::time::Duration;

use serde::Deserialize;

use crate::client::{endpoint_ok, server_proxy};
use crate::service::CaptchaAnswer;

/// One device bound to the account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct AccountDevice {
    #[serde(default)]
    pub device_code: String,
    #[serde(default)]
    pub first_ms: u64,
    #[serde(default)]
    pub last_ms: u64,
}

/// Account snapshot the server returns on register/login/me.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountInfo {
    pub email: String,
    /// Display name (server default `Eirid_<random>`; empty only
    /// from an old worker that predates profiles).
    pub username: String,
    /// Avatar data URL (png/jpeg/webp, <=128KB decoded); empty =
    /// render the mint letter avatar ([`avatar_initial`]).
    pub avatar: String,
    /// SHA-256 hex of `avatar` (empty when no avatar); heartbeats
    /// carry only this, a change means "refetch /auth/me".
    pub avatar_hash: String,
    pub banned: bool,
    pub devices: Vec<AccountDevice>,
    pub device_limit: u64,
    /// Entitlement from account-bound licenses on this device.
    pub entitled: bool,
    pub permanent: bool,
    pub expires_ms: Option<u64>,
    /// Pending deletion request time (unix ms, 0 = none): the
    /// account is in its cooling-off period until purged or the
    /// deletion is cancelled.
    pub delete_requested_ms: u64,
}

/// Where a login happened, as the server located the IP.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoginPlace {
    pub country: String,
    pub region: String,
    pub city: String,
    pub at_ms: u64,
}

/// The server flagged this login as from a different place than
/// the previous one; the UI reminds the user to check it was
/// really them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ForeignLogin {
    pub previous: LoginPlace,
    pub current: LoginPlace,
}

/// One row of `GET /auth/login-history`: when/where this
/// account signed in, and whether the server flagged the place
/// as different from the previous login （异地）. The IP is the
/// account owner's own, shown back to them only.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoginHistoryEntry {
    pub device_code: String,
    pub country: String,
    pub region: String,
    pub city: String,
    pub ip: String,
    pub at_ms: u64,
    pub foreign: bool,
}

/// Register/login result: fresh session token plus, on register,
/// the one-time recovery code (shown once, never stored server
/// side in plain text).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuthOutcome {
    pub token: String,
    pub recovery_code: String,
    pub info: AccountInfo,
    /// Set when this login's place differs from the last one.
    pub foreign_login: Option<ForeignLogin>,
}

/// Human-readable failure, preferring the server's own wording
/// (duplicate email, device limit with the bound list, …).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountError {
    pub message: String,
    pub devices: Vec<AccountDevice>,
    pub account_banned: bool,
    /// Too many failed attempts: fetch a captcha and retry with
    /// its answer attached.
    pub captcha_required: bool,
}

impl std::fmt::Display for AccountError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for AccountError {}

fn parse_info(value: &serde_json::Value) -> AccountInfo {
    let user = value.get("user");
    let entitlement = value.get("entitlement");
    let text = |key: &str| {
        user.and_then(|u| u.get(key))
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    AccountInfo {
        email: text("email"),
        username: text("username"),
        avatar: text("avatar"),
        avatar_hash: text("avatar_hash"),
        banned: user
            .and_then(|u| u.get("banned"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        devices: value
            .get("devices")
            .cloned()
            .and_then(|d| serde_json::from_value(d).ok())
            .unwrap_or_default(),
        device_limit: value
            .get("device_limit")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0),
        entitled: entitlement
            .and_then(|e| e.get("entitled"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        permanent: entitlement
            .and_then(|e| e.get("permanent"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        expires_ms: entitlement
            .and_then(|e| e.get("expires_ms"))
            .and_then(serde_json::Value::as_u64),
        delete_requested_ms: user
            .and_then(|u| u.get("delete_requested_ms"))
            .or_else(|| value.get("delete_requested_ms"))
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0),
    }
}

fn parse_place(value: Option<&serde_json::Value>) -> LoginPlace {
    let field = |key: &str| {
        value
            .and_then(|v| v.get(key))
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    LoginPlace {
        country: field("country"),
        region: field("region"),
        city: field("city"),
        at_ms: value
            .and_then(|v| v.get("at_ms"))
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0),
    }
}

fn parse_foreign_login(value: &serde_json::Value) -> Option<ForeignLogin> {
    let foreign = value.get("foreign_login").filter(|v| !v.is_null())?;
    Some(ForeignLogin {
        previous: parse_place(foreign.get("previous")),
        current: parse_place(foreign.get("current")),
    })
}

fn parse_error(value: &serde_json::Value, status: u16) -> AccountError {
    AccountError {
        message: value
            .get("error")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| format!("服务器返回 {status}，稍后再试")),
        devices: value
            .get("devices")
            .cloned()
            .and_then(|d| serde_json::from_value(d).ok())
            .unwrap_or_default(),
        account_banned: value
            .get("account_banned")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        captcha_required: value
            .get("captcha_required")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
    }
}

/// One auth request. Server error bodies carry human wording, so
/// HTTP error statuses are read, not treated as transport errors.
pub(crate) fn auth_request(
    endpoint: &str,
    method: &str,
    path: &str,
    token: &str,
    payload: Option<&serde_json::Value>,
) -> Result<serde_json::Value, AccountError> {
    let endpoint = endpoint.trim().trim_end_matches('/');
    if !endpoint_ok(endpoint) {
        return Err(AccountError {
            message: "服务器地址不可用，先在设置里确认服务器地址".into(),
            devices: Vec::new(),
            account_banned: false,
            captcha_required: false,
        });
    }
    let url = format!("{endpoint}{path}");
    let agent = ureq::Agent::config_builder()
        .proxy(server_proxy())
        .timeout_global(Some(Duration::from_secs(30)))
        .https_only(url.starts_with("https://"))
        .http_status_as_error(false)
        .build()
        .new_agent();
    let auth = (!token.is_empty()).then(|| format!("Bearer {token}"));
    let response = if method == "GET" {
        let mut request = agent.get(&url).header("content-type", "application/json");
        if let Some(auth) = &auth {
            request = request.header("authorization", auth);
        }
        request.call()
    } else {
        let body = match payload {
            Some(payload) => serde_json::to_vec(payload).map_err(|_| AccountError {
                message: "请求组装失败".into(),
                devices: Vec::new(),
                account_banned: false,
                captcha_required: false,
            })?,
            None => b"{}".to_vec(),
        };
        let mut request = agent.post(&url).header("content-type", "application/json");
        if let Some(auth) = &auth {
            request = request.header("authorization", auth);
        }
        request.send(&body[..])
    }
    .map_err(|e| AccountError {
        message: format!("连不上服务器：{e}"),
        devices: Vec::new(),
        account_banned: false,
        captcha_required: false,
    })?;
    let status = response.status().as_u16();
    let mut bytes = Vec::new();
    response
        .into_body()
        .into_reader()
        .take((1 << 20) + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| AccountError {
            message: format!("读取服务器响应失败：{e}"),
            devices: Vec::new(),
            account_banned: false,
            captcha_required: false,
        })?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_default();
    if (200..300).contains(&status)
        && value.get("ok").and_then(serde_json::Value::as_bool) != Some(false)
    {
        Ok(value)
    } else {
        Err(parse_error(&value, status))
    }
}

fn outcome(value: &serde_json::Value) -> AuthOutcome {
    AuthOutcome {
        token: value
            .get("token")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        recovery_code: value
            .get("recovery_code")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        info: parse_info(value),
        foreign_login: parse_foreign_login(value),
    }
}

pub fn account_register(
    endpoint: &str,
    email: &str,
    password: &str,
    device_code: &str,
) -> Result<AuthOutcome, AccountError> {
    account_register_with_captcha(endpoint, email, password, device_code, None)
}

/// Register, carrying a captcha answer when the server asked
/// for one (`captcha_required` on the previous attempt).
pub fn account_register_with_captcha(
    endpoint: &str,
    email: &str,
    password: &str,
    device_code: &str,
    captcha: Option<&CaptchaAnswer>,
) -> Result<AuthOutcome, AccountError> {
    let mut payload = serde_json::json!({
        "email": email, "password": password, "device_code": device_code,
    });
    if let Some(captcha) = captcha {
        payload["captcha_id"] = captcha.captcha_id.clone().into();
        payload["captcha_answer"] = captcha.captcha_answer.clone().into();
    }
    let value = auth_request(endpoint, "POST", "/auth/register", "", Some(&payload))?;
    Ok(outcome(&value))
}

pub fn account_login(
    endpoint: &str,
    email: &str,
    password: &str,
    device_code: &str,
) -> Result<AuthOutcome, AccountError> {
    account_login_with_captcha(endpoint, email, password, device_code, None)
}

/// Login, carrying a captcha answer when the server asked for
/// one (`captcha_required` on the previous attempt).
pub fn account_login_with_captcha(
    endpoint: &str,
    email: &str,
    password: &str,
    device_code: &str,
    captcha: Option<&CaptchaAnswer>,
) -> Result<AuthOutcome, AccountError> {
    let mut payload = serde_json::json!({
        "email": email, "password": password, "device_code": device_code,
    });
    if let Some(captcha) = captcha {
        payload["captcha_id"] = captcha.captcha_id.clone().into();
        payload["captcha_answer"] = captcha.captcha_answer.clone().into();
    }
    let value = auth_request(endpoint, "POST", "/auth/login", "", Some(&payload))?;
    Ok(outcome(&value))
}

pub fn account_me(endpoint: &str, token: &str) -> Result<AccountInfo, AccountError> {
    Ok(parse_info(&auth_request(
        endpoint, "GET", "/auth/me", token, None,
    )?))
}

pub fn account_logout(endpoint: &str, token: &str) -> Result<(), AccountError> {
    auth_request(endpoint, "POST", "/auth/logout", token, None).map(|_| ())
}

/// Letter-avatar initial for a username: first character
/// uppercased ("E" for the default `Eirid_…` names and for an
/// empty username). Client, site and admin render the same
/// mint-background white letter when no avatar image is set.
pub fn avatar_initial(username: &str) -> String {
    username
        .trim()
        .chars()
        .next()
        .map(|c| c.to_uppercase().collect::<String>())
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| "E".to_owned())
}

/// Edits the display profile (`POST /auth/profile`): `None`
/// leaves a field untouched, `Some("")` avatar clears back to
/// the letter avatar. Returns the fresh account snapshot.
pub fn account_update_profile(
    endpoint: &str,
    token: &str,
    username: Option<&str>,
    avatar: Option<&str>,
) -> Result<AccountInfo, AccountError> {
    let mut payload = serde_json::json!({});
    if let Some(username) = username {
        payload["username"] = username.into();
    }
    if let Some(avatar) = avatar {
        payload["avatar"] = avatar.into();
    }
    Ok(parse_info(&auth_request(
        endpoint,
        "POST",
        "/auth/profile",
        token,
        Some(&payload),
    )?))
}

pub fn account_change_password(
    endpoint: &str,
    token: &str,
    old_password: &str,
    new_password: &str,
) -> Result<(), AccountError> {
    account_change_password_with_options(endpoint, token, old_password, new_password, true)
        .map(|_| ())
}

/// Change password verifying the old one. `logout_others`
/// (the checkbox in settings / on the site, default on) kills
/// every other session; off keeps other devices signed in.
/// Returns how many other sessions were revoked.
pub fn account_change_password_with_options(
    endpoint: &str,
    token: &str,
    old_password: &str,
    new_password: &str,
    logout_others: bool,
) -> Result<u64, AccountError> {
    let value = auth_request(
        endpoint,
        "POST",
        "/auth/change-password",
        token,
        Some(&serde_json::json!({
            "old_password": old_password, "new_password": new_password,
            "logout_others": logout_others,
        })),
    )?;
    Ok(value
        .get("sessions_revoked")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0))
}

/// Password reset with the recovery code; returns the fresh
/// recovery code (the old one dies with the reset).
pub fn account_reset_password(
    endpoint: &str,
    email: &str,
    recovery_code: &str,
    new_password: &str,
) -> Result<String, AccountError> {
    let value = auth_request(
        endpoint,
        "POST",
        "/auth/reset-password",
        "",
        Some(&serde_json::json!({
            "email": email, "recovery_code": recovery_code,
            "new_password": new_password,
        })),
    )?;
    Ok(value
        .get("recovery_code")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned())
}

pub fn account_unbind_device(
    endpoint: &str,
    token: &str,
    device_code: &str,
) -> Result<Vec<AccountDevice>, AccountError> {
    let value = auth_request(
        endpoint,
        "POST",
        "/auth/unbind-device",
        token,
        Some(&serde_json::json!({ "device_code": device_code })),
    )?;
    Ok(value
        .get("devices")
        .cloned()
        .and_then(|d| serde_json::from_value(d).ok())
        .unwrap_or_default())
}

/// Binds an activation license (already activated on this
/// machine, so the server knows it) to the account.
pub fn account_bind_license(
    endpoint: &str,
    token: &str,
    license_id: &str,
) -> Result<AccountInfo, AccountError> {
    Ok(parse_info(&auth_request(
        endpoint,
        "POST",
        "/auth/bind-license",
        token,
        Some(&serde_json::json!({ "license_id": license_id })),
    )?))
}

fn parse_login_history(value: &serde_json::Value) -> Vec<LoginHistoryEntry> {
    let text = |row: &serde_json::Value, key: &str| {
        row.get(key)
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    value
        .get("login_history")
        .and_then(serde_json::Value::as_array)
        .map(|rows| {
            rows.iter()
                .take(50)
                .map(|row| LoginHistoryEntry {
                    device_code: text(row, "device_code"),
                    country: text(row, "country"),
                    region: text(row, "region"),
                    city: text(row, "city"),
                    ip: text(row, "ip"),
                    at_ms: row
                        .get("at_ms")
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(0),
                    foreign: row
                        .get("foreign")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Recent sign-ins for the logged-in account (newest first,
/// server-capped at 50), so a foreign-login warning can be
/// checked after the fact, not only at login time.
pub fn account_login_history(
    endpoint: &str,
    token: &str,
) -> Result<Vec<LoginHistoryEntry>, AccountError> {
    Ok(parse_login_history(&auth_request(
        endpoint,
        "GET",
        "/auth/login-history",
        token,
        None,
    )?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_account_payload_and_errors() {
        let value = serde_json::json!({
            "ok": true, "token": "abc", "recovery_code": "AAAA-BBBB",
            "user": {"id": 1, "email": "a@test.com", "banned": false,
                     "username": "池小池_01",
                     "avatar": "data:image/png;base64,iVBORw0KGgo=",
                     "avatar_hash": "abc123"},
            "devices": [{"device_code": "E-AAAA", "first_ms": 1, "last_ms": 2}],
            "device_limit": 3,
            "entitlement": {"entitled": true, "permanent": false,
                            "expires_ms": 123456},
        });
        let out = outcome(&value);
        assert_eq!(out.token, "abc");
        assert_eq!(out.recovery_code, "AAAA-BBBB");
        assert_eq!(out.info.email, "a@test.com");
        assert_eq!(out.info.username, "池小池_01");
        assert!(out.info.avatar.starts_with("data:image/png"));
        assert_eq!(out.info.avatar_hash, "abc123");
        assert_eq!(avatar_initial("Eirid_AB3K9Q"), "E");
        assert_eq!(avatar_initial("池小池"), "池");
        assert_eq!(avatar_initial("alice"), "A");
        assert_eq!(avatar_initial(""), "E");
        assert_eq!(avatar_initial("  "), "E");
        assert_eq!(out.info.devices.len(), 1);
        assert!(out.info.entitled && out.info.expires_ms == Some(123456));

        let err = parse_error(
            &serde_json::json!({
                "ok": false, "error": "设备已满",
                "devices": [{"device_code": "E-BBBB"}],
                "account_banned": true,
            }),
            409,
        );
        assert_eq!(err.message, "设备已满");
        assert_eq!(err.devices[0].device_code, "E-BBBB");
        assert!(err.account_banned);
        assert!(!err.captcha_required);

        // Captcha gate + foreign-login + pending deletion parse.
        let gated = parse_error(
            &serde_json::json!({"ok": false, "error": "请先完成验证",
                                "captcha_required": true}),
            400,
        );
        assert!(gated.captcha_required);
        let foreign = outcome(&serde_json::json!({
            "ok": true, "token": "t",
            "user": {"email": "a@test.com", "delete_requested_ms": 42},
            "foreign_login": {
                "previous": {"country": "CN", "region": "内蒙古",
                             "city": "呼和浩特", "at_ms": 100},
                "current": {"country": "US", "region": "CA",
                            "city": "San Jose", "at_ms": 200},
            },
        }));
        let notice = foreign.foreign_login.expect("foreign login parsed");
        assert_eq!(notice.previous.city, "呼和浩特");
        assert_eq!(notice.current.country, "US");
        assert_eq!(notice.current.at_ms, 200);
        assert_eq!(foreign.info.delete_requested_ms, 42);
        let plain = outcome(&serde_json::json!({"ok": true, "foreign_login": null}));
        assert!(plain.foreign_login.is_none());
        assert_eq!(plain.info.delete_requested_ms, 0);

        // Login history rows parse; missing/garbage = empty.
        let history = parse_login_history(&serde_json::json!({
            "ok": true,
            "login_history": [
                {"device_code": "E-AAAA", "country": "CN",
                 "region": "Inner Mongolia", "city": "Hohhot",
                 "ip": "203.0.113.7", "at_ms": 300, "foreign": true},
                {"device_code": "", "at_ms": 200},
            ],
        }));
        assert_eq!(history.len(), 2);
        assert!(history[0].foreign && history[0].city == "Hohhot");
        assert_eq!(history[1].at_ms, 200);
        assert!(parse_login_history(&serde_json::json!({})).is_empty());
    }
}
