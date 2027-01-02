use eirvan_i18n::t;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use semver::Version;
use serde::{Deserialize, Serialize};

use crate::install::{Pending, StartupAction, apply_binary, restore_previous};
use crate::{
    Artifact, CHANNEL_URLS, Manifest, ManifestError, PUBLIC_KEY, Product, RECOVERY_PUBLIC_KEY,
    Release, VerifiedManifest, valid_link_url, verify_trusted,
};

/// License heartbeat cadence bounds. The publisher sets the
/// interval in the admin app (stored server-side); every heartbeat
/// answer carries it and the client retimes its next beat.
/// Offline / first run: last remembered value, else the default.
pub const HEARTBEAT_INTERVAL_DEFAULT_SEC: u64 = 300;
pub const HEARTBEAT_INTERVAL_MIN_SEC: u64 = 30;
pub const HEARTBEAT_INTERVAL_MAX_SEC: u64 = 3600;

/// A server-sent (or persisted) interval inside the allowed
/// range, else `None` (keep whatever cadence is already in use).
pub fn valid_heartbeat_interval_sec(sec: u64) -> Option<u64> {
    (HEARTBEAT_INTERVAL_MIN_SEC..=HEARTBEAT_INTERVAL_MAX_SEC)
        .contains(&sec)
        .then_some(sec)
}

/// Proxy for backend traffic: environment variables first, then
/// the Windows system proxy (WinINET registry — what Clash/VPN
/// GUIs set; browsers honour it, ureq does not by default).
/// Without this the heartbeat silently times out on machines
/// where workers.dev is only reachable through the proxy, so
/// server verdicts (ban, trial, one-click global activation)
/// never land even though the admin app — fixed earlier —
/// connects fine.
pub fn server_proxy() -> Option<ureq::Proxy> {
    if let Some(proxy) = ureq::Proxy::try_from_env() {
        return Some(proxy);
    }
    // Cached 60s: the registry lookup spawns reg.exe twice and
    // this runs on every heartbeat/request — background process
    // churn users perceive as a console flash. A proxy toggle
    // still takes effect within a minute.
    static CACHE: std::sync::Mutex<Option<(std::time::Instant, Option<String>)>> =
        std::sync::Mutex::new(None);
    if let Ok(cache) = CACHE.lock()
        && let Some((at, url)) = &*cache
        && at.elapsed() < Duration::from_secs(60)
    {
        return url.as_deref().and_then(|url| ureq::Proxy::new(url).ok());
    }
    let url = windows_proxy_url();
    if let Ok(mut cache) = CACHE.lock() {
        *cache = Some((std::time::Instant::now(), url.clone()));
    }
    url.as_deref().and_then(|url| ureq::Proxy::new(url).ok())
}

#[cfg(windows)]
fn windows_proxy_url() -> Option<String> {
    let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings";
    let enabled = reg_query(key, "ProxyEnable")?;
    if !enabled.trim_end().ends_with("0x1") {
        return None;
    }
    let server = reg_query(key, "ProxyServer")?;
    proxy_server_to_url(&server)
}

#[cfg(not(windows))]
fn windows_proxy_url() -> Option<String> {
    None
}

#[cfg(windows)]
fn reg_query(key: &str, value: &str) -> Option<String> {
    use std::os::windows::process::CommandExt as _;
    // CREATE_NO_WINDOW: this runs on every heartbeat (proxy
    // lookup), and without the flag a console window flashed on
    // screen every few minutes while the app was running.
    let out = std::process::Command::new("reg")
        .args(["query", key, "/v", value])
        .creation_flags(0x0800_0000)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .find(|line| line.contains(value))
        .and_then(|line| line.split_whitespace().last())
        .map(str::to_owned)
}

/// `127.0.0.1:7890` or
/// `http=127.0.0.1:7890;https=127.0.0.1:7890;socks=127.0.0.1:7891`.
#[cfg(any(windows, test))]
pub(crate) fn proxy_server_to_url(server: &str) -> Option<String> {
    let server = server.trim();
    if server.is_empty() {
        return None;
    }
    if !server.contains('=') {
        return Some(format!("http://{server}"));
    }
    let mut http = None;
    let mut socks = None;
    for part in server.split(';') {
        let Some((kind, addr)) = part.split_once('=') else {
            continue;
        };
        match kind.trim().to_ascii_lowercase().as_str() {
            "https" => return Some(format!("http://{}", addr.trim())),
            "http" => http = Some(addr.trim().to_owned()),
            "socks" => socks = Some(addr.trim().to_owned()),
            _ => {}
        }
    }
    http.map(|addr| format!("http://{addr}"))
        .or_else(|| socks.map(|addr| format!("socks5://{addr}")))
}

const MANIFEST_LIMIT: u64 = 4 << 20;
const BINARY_LIMIT: u64 = 512 << 20;
const MAX_ATTEMPTS: u8 = 2;

#[derive(Debug)]
pub enum ClientError {
    Manifest(ManifestError),
    Io(std::io::Error),
    Offline(String),
    Corrupt,
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Manifest(v0) => write!(f, "{}", v0),
            Self::Io(v0) => write!(
                f,
                "{}",
                t("读写失败：{0}")
                    .to_owned()
                    .replace("{0}", &v0.to_string())
            ),
            Self::Offline(v0) => write!(
                f,
                "{}",
                t("两条线路都无法连接：{0}")
                    .to_owned()
                    .replace("{0}", &v0.to_string())
            ),
            Self::Corrupt => write!(f, "{}", t("下载内容校验失败").to_owned()),
        }
    }
}

impl std::error::Error for ClientError {}

impl From<ManifestError> for ClientError {
    fn from(value: ManifestError) -> Self {
        Self::Manifest(value)
    }
}

impl From<std::io::Error> for ClientError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

/// Entry-point visibility from the server (heartbeat
/// `entry_visibility`): whether login / register / activation
/// entries are shown in the client and on the site. Default all
/// shown; hiding is display only — auth/activation keep working
/// and a logged-in account keeps its full UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryVisibility {
    #[serde(default = "default_true")]
    pub show_login: bool,
    #[serde(default = "default_true")]
    pub show_register: bool,
    #[serde(default = "default_true")]
    pub show_activation: bool,
}

impl Default for EntryVisibility {
    fn default() -> Self {
        Self {
            show_login: true,
            show_register: true,
            show_activation: true,
        }
    }
}

impl EntryVisibility {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Parses the heartbeat object; missing fields stay shown,
    /// only an explicit `false` hides an entry.
    pub fn parse(value: Option<&serde_json::Value>) -> Option<Self> {
        let value = value.filter(|v| v.is_object())?;
        let shown = |key: &str| {
            value
                .get(key)
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(true)
        };
        Some(Self {
            show_login: shown("show_login"),
            show_register: shown("show_register"),
            show_activation: shown("show_activation"),
        })
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct State {
    /// Random, local only; decides rollout membership.
    pub install_id: String,
    pub last_sequence: u64,
    /// Main public key installed by a recovery-key rotation, if any.
    /// Once set, manifests signed by the embedded main key are refused.
    #[serde(default)]
    pub rotated_public_key: Option<String>,
    #[serde(default)]
    pub read_announcements: Vec<u64>,
    /// History announcements the user deleted locally (the × on a
    /// history row). Only ever holds ids that were already read, so
    /// deleting history never changes the unread badge. `default`
    /// keeps state files written before this field existed readable
    /// instead of resetting the whole state.
    #[serde(default)]
    pub deleted_announcements: Vec<u64>,
    /// Versions that failed to start on this machine.
    #[serde(default)]
    pub blocked: Vec<Version>,
    /// Last successful device report (device code + version), used
    /// to report at most once a day. Only ever set while the user
    /// has reporting switched on.
    #[serde(default)]
    pub last_report_ms: u64,
    /// Last ban the license heartbeat (or a timed expiry) confirmed.
    /// Persisted so a banned device that reopens offline still sees
    /// the banned screen; a successful heartbeat that reports no ban
    /// clears it, and a timed ban stops applying at `until_ms`.
    /// Reinstalling the app loses this file, but the hardware device
    /// code is unchanged, so the next heartbeat re-detects the ban.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ban: Option<BanInfo>,
    /// License id the backend reported revoked, if any. While set,
    /// that activation no longer unlocks pro features.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub revoked_license_id: String,
    /// Server time (unix ms) from the last successful license
    /// heartbeat, and the local wall-clock reading at that moment.
    /// Together they anchor activation expiry to server time: a
    /// rolled-back local clock cannot extend a license, because
    /// effective time never goes below the last known server time
    /// and a rollback since the heartbeat is an anomaly that
    /// requires online re-verification.
    #[serde(default)]
    pub last_server_time_ms: u64,
    #[serde(default)]
    pub last_heartbeat_local_ms: u64,
    /// Offline grace anchor for a code that has never reached the
    /// server: hash of the code and when it was first seen. Seven
    /// days without a successful heartbeat (from the last server
    /// time, or from first sight when never online) and pro
    /// features pause until the client can verify online again.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub grace_code_hash: String,
    #[serde(default)]
    pub grace_start_ms: u64,
    /// Same-machine renewal extension: entering a new timed code
    /// while the old one is still valid extends expiry by the new
    /// code's duration instead of discarding the remaining time.
    /// Keyed by the new code's license id; permanent codes never
    /// need (or accept) an extension.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub renewed_license_id: String,
    #[serde(default)]
    pub renewed_until_ms: u64,
    /// License identities already consumed on this machine
    /// (license id, or `hash:<code hash>` for legacy codes
    /// without one). A consumed timed code never stacks its
    /// duration again — re-entering the same code, or switching
    /// back to an earlier code after renewing with a newer one,
    /// must not extend expiry a second time.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub consumed_license_ids: Vec<String>,
    /// Local time the current account entitlement was last
    /// confirmed online (login/refresh/heartbeat). Anchors the
    /// offline grace for account entitlements — permanent ones
    /// included — when no heartbeat server time is known yet;
    /// 0 = never confirmed.
    #[serde(default)]
    pub account_entitlement_anchor_ms: u64,
    /// Last heartbeat interval the server sent (seconds, 0 =
    /// never told). Persisted so an offline start keeps the
    /// publisher's cadence instead of falling back to 5 minutes.
    #[serde(default)]
    pub heartbeat_interval_sec: u64,
    /// Last region-policy verdict the heartbeat confirmed
    /// (publisher message while blocked, empty = allowed).
    /// Persisted like the ban so reopening offline keeps the
    /// 「该地区暂未开放」screen; the next successful heartbeat
    /// clears or replaces it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub region_block_message: String,
    /// Logged-in account (empty email = logged out). The session
    /// token lives here, in the user-profile state file — same
    /// trust level as the stored activation code; the server
    /// stores only its hash and it can be revoked by logout,
    /// password change/reset, unbinding or an account ban.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub account_email: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub account_token: String,
    /// Last account verdict the heartbeat confirmed, persisted
    /// like the ban: banned accounts see the account screen
    /// offline too; entitlement expiry (0 = none, u64::MAX =
    /// permanent) lets account-bound licenses unlock pro
    /// features between heartbeats.
    /// Display profile of the logged-in account (username +
    /// avatar data URL), persisted so settings shows them
    /// offline; refreshed by login/me/profile edits and by the
    /// heartbeat avatar-hash check.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub account_username: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub account_avatar: String,
    /// Last entry-visibility verdict the heartbeat confirmed,
    /// persisted so a hidden entry stays hidden offline; an old
    /// worker that sends none leaves it untouched.
    #[serde(default, skip_serializing_if = "EntryVisibility::is_default")]
    pub entry_visibility: EntryVisibility,
    #[serde(default)]
    pub account_banned: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub account_ban_note: String,
    #[serde(default)]
    pub account_entitled_until_ms: u64,
    /// Server announcements last delivered by heartbeat/push and
    /// which of them the user already read (read ones never pop
    /// again; they stay viewable until they expire server-side).
    #[serde(default)]
    pub server_announcements: Vec<ServerAnnouncement>,
    #[serde(default)]
    pub read_server_announcements: Vec<u64>,
    /// Publisher replies to this device's feedback, kept locally
    /// so they stay readable after the server marks them read.
    #[serde(default)]
    pub feedback_replies: Vec<FeedbackReply>,
    /// Forced-upgrade verdict (publisher min-version): message
    /// while this build is below it, empty = allowed. Persisted
    /// like the ban; the next heartbeat clears or replaces it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub force_update_message: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub min_version: String,
    /// Gray-release state: publisher percentage (0 = never told,
    /// treated as 100) and whether this device is in the bucket.
    #[serde(default)]
    pub update_rollout_percent: u64,
    #[serde(default = "default_true")]
    pub update_rollout_hit: bool,
    /// Entitlement snapshot from the last heartbeat that carried
    /// one (trial / paid / support / feature overrides). Persisted
    /// so an offline start still shows the trial countdown, the
    /// support contacts and the server feature kill-switches, and
    /// an unexpired trial keeps unlocking pro features offline.
    /// A heartbeat from an older worker (no entitlement fields at
    /// all) leaves this snapshot untouched; a heartbeat that
    /// carries any entitlement field replaces it wholesale, so a
    /// trial the publisher ended really ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trial_until_ms: Option<u64>,
    /// Server-computed trial days left at the last heartbeat.
    /// Display fallback when no `trial_until_ms` was sent; when
    /// the timestamp exists the countdown is recomputed from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trial_days_left: Option<i64>,
    /// Server says this device holds a paid entitlement (e.g. a
    /// redeemed code extended it). Counts as activated alongside
    /// a signed activation code / unexpired trial.
    #[serde(default, skip_serializing_if = "is_false")]
    pub paid: bool,
    /// Publisher's one-click activate-everyone switch, from the
    /// last heartbeat (or its broadcast push). Persisted like
    /// the trial snapshot so an offline reopen keeps the
    /// verdict within the offline grace; the next heartbeat
    /// replaces it wholesale, so switching it off server-side
    /// restores this device's own code/account/trial verdict
    /// exactly as it was. It is a separate layer on purpose:
    /// it never rewrites `paid` / trial fields locally.
    #[serde(default, skip_serializing_if = "is_false")]
    pub global_activation_enabled: bool,
    /// When the publisher last flipped the switch (server ms,
    /// 0 = never told). Display/audit context only.
    #[serde(default)]
    pub global_activation_updated_ms: u64,
    #[serde(default, skip_serializing_if = "SupportInfo::is_empty")]
    pub support: SupportInfo,
    /// Server feature overrides (`feature_id -> enabled`). Only
    /// `false` bites: it force-disables the feature at the same
    /// dispatch layer as the signed-manifest switches. `true`
    /// never overrides a manifest/local off — the signed
    /// manifest stays the master switch (see
    /// [`feature_override_allows`]).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub feature_overrides: std::collections::BTreeMap<String, bool>,
    /// Anonymous feature-usage counts waiting for the next
    /// heartbeat (feature id -> count; never document content).
    /// Cleared only after a successful heartbeat carries them.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub pending_usage: std::collections::BTreeMap<String, u64>,
    /// A/B experiment assignments from the last heartbeat:
    /// feature id -> variant ("a"/"b"). Persisted so the variant
    /// is stable offline and across restarts.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub experiment_variants: std::collections::BTreeMap<String, String>,
    /// Invite campaign verdict from the last heartbeat
    /// (`invite:{enabled,reward_days}`). Defaults on (old worker
    /// sends nothing: keep the entry, the claim call still
    /// enforces server-side); an explicit off blocks the
    /// `invite_friends` commands at dispatch. Persisted so an
    /// offline reopen keeps the publisher's verdict.
    #[serde(default)]
    pub invite_disabled: bool,
    #[serde(default)]
    pub invite_reward_days: u64,
    /// Server-side grant expiry (payment-callback开通 via the
    /// open API), from the last heartbeat. While in the future
    /// (server-anchored), pro features unlock without a code.
    #[serde(default)]
    pub grant_expires_ms: u64,
    /// Renewal reminder config from the server (remind this many
    /// days before expiry; 0 = off) + purchase link.
    #[serde(default)]
    pub renewal_remind_days: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub renewal_purchase_url: String,
    /// Expiry (ms) the renewal reminder was last shown for, so
    /// one expiry reminds once, not on every heartbeat.
    #[serde(default)]
    pub renewal_reminded_for_ms: u64,
    /// Blacklist entries synced from the server (heartbeat delta)
    /// or imported from a signed export file, for offline bans.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blacklist_entries: Vec<BlacklistShareEntry>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub blacklist_hash: String,
    /// Pinned Ed25519 public key (base64url x) of the signed
    /// blacklist export, set on first import (TOFU).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub blacklist_public_key: String,
    /// Server maintenance verdict from the last heartbeat
    /// (enabled + publisher message). Persisted like the ban so
    /// reopening offline still shows the maintenance screen; the
    /// next successful heartbeat clears or replaces it.
    #[serde(default)]
    pub maintenance_enabled: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub maintenance_message: String,
    /// This build was disabled server-side (forced upgrade):
    /// persisted like maintenance, cleared by a heartbeat that
    /// no longer reports it (e.g. after upgrading).
    #[serde(default)]
    pub version_disabled: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub version_disabled_message: String,
    /// When the logged-in account asked to be deleted (unix ms,
    /// 0 = no pending deletion). Persisted so the cooling-off
    /// notice and cancel entry survive an offline reopen.
    #[serde(default)]
    pub account_delete_requested_ms: u64,
    pending: Option<Pending>,
}

fn default_true() -> bool {
    true
}

/// One publisher announcement delivered by the backend (admin
/// 「公告」), distinct from signed-manifest announcements.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerAnnouncement {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub starts_ms: u64,
    #[serde(default)]
    pub ends_ms: Option<u64>,
    #[serde(default = "default_true")]
    pub popup: bool,
    #[serde(default)]
    pub created_ms: u64,
    /// Delivered only to this device (segmented push), never
    /// part of the heartbeat announcement list. Heartbeat
    /// merges keep local-only entries instead of wiping them;
    /// a later heartbeat carrying the same id replaces it with
    /// the server version. Legacy push entries persisted before
    /// this field existed have `created_ms == 0` and are treated
    /// the same way by the merge.
    #[serde(default, skip_serializing_if = "is_false")]
    pub local_only: bool,
}

/// Publisher reply to one of this device's feedback items.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedbackReply {
    #[serde(default)]
    pub id: u64,
    /// The original feedback text, echoed for context.
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub reply: String,
    #[serde(default)]
    pub reply_ms: u64,
}

/// A device ban as enforced by the client: publisher note shown to
/// the user plus the timed-ban end (`None` = permanent).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BanInfo {
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub until_ms: Option<u64>,
}

impl BanInfo {
    pub fn is_active(&self, now_ms: u64) -> bool {
        self.until_ms.is_none_or(|until| now_ms < until)
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Publisher support contacts from the heartbeat (`support`
/// object). Every field is optional; the UI shows exactly the
/// ones that are present. `url` is only kept when it is a valid
/// http(s) link, so a malformed server value can never turn the
/// support button into an arbitrary-scheme opener.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupportInfo {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub qq: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub wechat: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub email: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
}

impl SupportInfo {
    pub fn is_empty(&self) -> bool {
        self.qq.is_empty() && self.wechat.is_empty() && self.email.is_empty() && self.url.is_empty()
    }

    /// Parses the heartbeat `support` object; missing / non-string
    /// fields become empty, values are trimmed and length-capped.
    fn parse(value: Option<&serde_json::Value>) -> Self {
        let field = |key: &str| {
            value
                .and_then(|support| support.get(key))
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .trim()
                .chars()
                .take(200)
                .collect::<String>()
        };
        let url = field("url");
        Self {
            qq: field("qq"),
            wechat: field("wechat"),
            email: field("email"),
            url: if valid_link_url(&url) {
                url
            } else {
                String::new()
            },
        }
    }
}

/// Whether the server trial currently unlocks pro features.
/// The expiry timestamp wins when present (judged against the
/// caller's effective, server-anchored now); the server-computed
/// days-left is only the fallback for answers without a
/// timestamp. No trial fields at all = no trial.
pub fn trial_active(
    trial_until_ms: Option<u64>,
    trial_days_left: Option<i64>,
    now_ms: u64,
) -> bool {
    match trial_until_ms {
        Some(until) => now_ms < until,
        None => trial_days_left.is_some_and(|days| days > 0),
    }
}

/// Whether the publisher's one-click activate-everyone switch
/// currently unlocks pro features. The cached verdict rides
/// the same server-anchored clock rules as a trial: within
/// the offline grace (7 days from the last heartbeat) an
/// offline reopen stays activated, past the grace — or with a
/// rolled-back clock — it pauses until the next heartbeat
/// re-confirms, so a switch turned off while this device was
/// away cannot keep unlocking forever. `enabled` is the last
/// server verdict; this never touches code/account/trial
/// state, the host unions the layers.
pub fn global_activation_active(
    enabled: bool,
    time_verdict: &Result<u64, LicenseTimeError>,
) -> bool {
    enabled && time_verdict.is_ok()
}

/// The one entitlement union the host asks: any single source
/// (signed code, account-bound license, server trial/paid,
/// open-API grant, global switch) unlocks, none of them
/// vetoes another. Turning the global switch off therefore
/// restores exactly the verdict the other sources give.
pub fn entitlement_union(
    code: bool,
    account: bool,
    server_trial_paid: bool,
    grant: bool,
    global_activation: bool,
) -> bool {
    code || account || server_trial_paid || grant || global_activation
}

/// Whether the server `paid` flag currently unlocks pro
/// features. `paid` is the server's verdict at the last
/// heartbeat, not a permanent local fact: when the answer also
/// carried a trial/entitlement expiry, that expiry bounds it,
/// so a paid entitlement that lapses while offline stops
/// unlocking instead of riding the stale flag forever. With no
/// expiry fields at all the flag stands on its own (still
/// bounded by the caller's offline-grace verdict).
pub fn paid_active(
    paid: bool,
    trial_until_ms: Option<u64>,
    trial_days_left: Option<i64>,
    now_ms: u64,
) -> bool {
    paid && (trial_until_ms.is_none() && trial_days_left.is_none()
        || trial_active(trial_until_ms, trial_days_left, now_ms))
}

/// Merges a heartbeat announcement list with what is already
/// held locally. The heartbeat list is authoritative for
/// server announcements (expired/withdrawn ones disappear),
/// but local-only entries (segmented pushes, which the
/// heartbeat list never carries) survive the merge — the push
/// handler itself triggers a heartbeat, which used to wipe
/// the announcement it had just delivered. A local-only entry
/// whose id the heartbeat now carries is replaced by the
/// server version. Retained local-only entries are capped so
/// the persisted list cannot grow without bound.
pub fn merge_server_announcements(
    local: &[ServerAnnouncement],
    heartbeat: Vec<ServerAnnouncement>,
) -> Vec<ServerAnnouncement> {
    const MAX_LOCAL_ONLY: usize = 20;
    let mut merged = heartbeat;
    let mut kept = 0;
    for announcement in local {
        let local_only = announcement.local_only || announcement.created_ms == 0;
        if !local_only || merged.iter().any(|held| held.id == announcement.id) {
            continue;
        }
        if kept >= MAX_LOCAL_ONLY {
            break;
        }
        kept += 1;
        merged.push(announcement.clone());
    }
    merged
}

/// A heartbeat answer is only applied when the server
/// explicitly confirmed success and stamped its time. An
/// error body, a proxy/captive-portal page that happens to be
/// JSON, or an old/misrouted endpoint answering without
/// `ok`/`server_time_ms` must not clear bans, entitlements or
/// announcements, nor anchor license time.
pub fn heartbeat_response_valid(value: &serde_json::Value) -> bool {
    value.get("ok").and_then(serde_json::Value::as_bool) == Some(true)
        && value
            .get("server_time_ms")
            .and_then(serde_json::Value::as_u64)
            .is_some_and(|server_time_ms| server_time_ms > 0)
}

/// Trial days left for display: whole days remaining, rounded up
/// so the last partial day still reads 「剩余 1 天」instead of 0
/// while the trial is active; 0 once expired. `None` when the
/// server never reported a trial.
pub fn trial_days_left_display(
    trial_until_ms: Option<u64>,
    trial_days_left: Option<i64>,
    now_ms: u64,
) -> Option<i64> {
    if let Some(until) = trial_until_ms {
        if now_ms >= until {
            return Some(0);
        }
        let remaining_ms = until - now_ms;
        return Some(remaining_ms.div_ceil(24 * 60 * 60 * 1000) as i64);
    }
    trial_days_left.map(|days| days.max(0))
}

/// One feature's verdict after the server override layer.
///
/// Semantics (deliberate, do not "fix" into a plain override):
/// the signed update manifest is the publisher's master switch
/// （后台开关总闸）— a manifest/local off always wins. The
/// heartbeat `feature_overrides` map is a per-device kill list
/// on top of it: `false` force-disables the feature at every
/// entry point (the host checks this in the same dispatch layer
/// as the manifest switches), while `true` merely means "no
/// server objection" and must not resurrect a feature the
/// manifest or a local switch turned off, nor grant pro
/// entitlement by itself.
pub fn feature_override_allows(manifest_enabled: bool, server_override: Option<bool>) -> bool {
    manifest_enabled && server_override != Some(false)
}

/// One feature's verdict after the A/B experiment layer.
/// Semantics: no experiment on the feature (`None`) leaves the
/// manifest + override verdict untouched. Inside an experiment
/// the variant is authoritative over the manifest — B group
/// walks the new behaviour (feature on, so a publisher can gray
/// a feature the manifest still has off), A group is the control
/// (feature off) — but a server kill (`feature_overrides` false,
/// e.g. a paid-only / region / version rule) still wins over B,
/// so an experiment can never resurrect a killed feature.
pub fn experiment_allows(
    manifest_enabled: bool,
    server_override: Option<bool>,
    variant_b: Option<bool>,
) -> bool {
    if server_override == Some(false) {
        return false;
    }
    match variant_b {
        None => manifest_enabled,
        Some(b) => b,
    }
}

#[derive(Debug, Clone)]
pub struct Client {
    product: Product,
    directory: PathBuf,
    pub version: Version,
}

impl Client {
    pub fn new(product: Product, version: Version) -> Self {
        let base = std::env::var_os("LOCALAPPDATA").map_or_else(std::env::temp_dir, PathBuf::from);
        Self::at(product, version, base.join("EIRVAN").join(product.key()))
    }

    pub fn at(product: Product, version: Version, directory: PathBuf) -> Self {
        Self {
            product,
            directory,
            version,
        }
    }

    pub fn product(&self) -> Product {
        self.product
    }

    pub fn configured() -> bool {
        !PUBLIC_KEY.trim().is_empty() && !RECOVERY_PUBLIC_KEY.trim().is_empty()
    }

    fn verify(&self, bytes: &[u8]) -> Result<VerifiedManifest, ManifestError> {
        let state = self.state();
        verify_trusted(
            bytes,
            PUBLIC_KEY,
            RECOVERY_PUBLIC_KEY,
            state.rotated_public_key.as_deref(),
        )
    }

    pub fn state(&self) -> State {
        let mut state: State = std::fs::read(self.directory.join("state.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        if state.install_id.is_empty() {
            let mut id = [0; 16];
            if getrandom::fill(&mut id).is_ok() {
                state.install_id = hex::encode(id);
                let _ = self.save_state(&state);
            }
        }
        state
    }

    pub fn save_state(&self, state: &State) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(state)?;
        self.write("state.json", &bytes)
    }

    fn write(&self, name: &str, bytes: &[u8]) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.directory)?;
        let mut file = tempfile::NamedTempFile::new_in(&self.directory)?;
        std::io::Write::write_all(&mut file, bytes)?;
        file.persist(self.directory.join(name))
            .map_err(|e| e.error)?;
        Ok(())
    }

    /// Last verified manifest, so switches also apply offline.
    pub fn cached(&self) -> Option<Manifest> {
        let bytes = std::fs::read(self.directory.join("channel.json")).ok()?;
        self.verify(&bytes).ok().map(|v| v.manifest)
    }

    /// Asks both mirrors at once and keeps the newest valid manifest, so a
    /// lagging mirror cannot hide a newer publication.
    pub fn refresh(&self) -> Result<Manifest, ClientError> {
        if !Self::configured() {
            return Err(ManifestError::NoKey.into());
        }
        let rotated = self.state().rotated_public_key;
        let results: Vec<Result<(Vec<u8>, VerifiedManifest), ClientError>> =
            std::thread::scope(|s| {
                let handles: Vec<_> = CHANNEL_URLS
                    .iter()
                    .map(|url| {
                        let rotated = rotated.clone();
                        s.spawn(move || {
                            let bytes = download(url, MANIFEST_LIMIT, Duration::from_secs(10))?;
                            let verified = verify_trusted(
                                &bytes,
                                PUBLIC_KEY,
                                RECOVERY_PUBLIC_KEY,
                                rotated.as_deref(),
                            )?;
                            Ok((bytes, verified))
                        })
                    })
                    .collect();
                handles.into_iter().filter_map(|h| h.join().ok()).collect()
            });

        let mut error = None;
        let mut best: Option<(Vec<u8>, VerifiedManifest)> = None;
        for result in results {
            match result {
                Ok(found) => {
                    if best
                        .as_ref()
                        .is_none_or(|b| found.1.manifest.sequence > b.1.manifest.sequence)
                    {
                        best = Some(found);
                    }
                }
                Err(e) => error = Some(e),
            }
        }
        let Some((bytes, verified)) = best else {
            return Err(error.unwrap_or(ClientError::Offline(t("无响应").into())));
        };
        match self.accept(&bytes, verified)? {
            Some(manifest) => Ok(manifest),
            // Stale mirrors only: keep what we already trust.
            None => self
                .cached()
                .ok_or(ClientError::Offline(t("线路内容过旧").into())),
        }
    }

    /// Persists a verified manifest unless its sequence rolls back.
    /// A rotation is only installed together with a manifest at least
    /// as new as the last one trusted, so replaying an old rotation
    /// publication cannot move the trust anchor backwards.
    fn accept(
        &self,
        bytes: &[u8],
        verified: VerifiedManifest,
    ) -> Result<Option<Manifest>, ClientError> {
        let mut state = self.state();
        if verified.manifest.sequence < state.last_sequence {
            return Ok(None);
        }
        state.last_sequence = verified.manifest.sequence;
        if let Some(new_key) = verified.rotated_to {
            state.rotated_public_key = Some(new_key);
        }
        self.write("channel.json", bytes)?;
        self.save_state(&state)?;
        Ok(Some(verified.manifest))
    }

    /// Downloads a release, preferring a delta, and swaps it in. The new
    /// version runs after a restart.
    pub fn install(&self, release: &Release, exe: &Path) -> Result<(), ClientError> {
        self.install_with_progress(release, exe, &|_, _| {})
    }

    /// Like [`Client::install`], reporting download progress as
    /// `(downloaded_bytes, total_bytes)` for whichever artifact is
    /// actually fetched (the delta patch when one matches this
    /// build, otherwise the full binary). Progress resets if a
    /// mirror or the full download has to restart the transfer;
    /// the final call reports the full size once the bytes verify.
    pub fn install_with_progress(
        &self,
        release: &Release,
        exe: &Path,
        progress: &(dyn Fn(u64, u64) + Send + Sync),
    ) -> Result<(), ClientError> {
        let current = std::fs::read(exe)?;
        let current_hash = blake3::hash(&current).to_hex().to_string();
        let delta = release
            .patches
            .iter()
            .find(|p| p.from_blake3 == current_hash)
            .and_then(|p| fetch_with_progress(&p.artifact, progress).ok())
            .and_then(|patch| apply_delta(&current, &patch, &release.artifact).ok());
        let binary = match delta {
            Some(binary) => binary,
            None => fetch_with_progress(&release.artifact, progress)?,
        };
        apply_binary(exe, &binary)?;
        let mut state = self.state();
        state.pending = Some(Pending {
            version: release.version.clone(),
            attempts: 0,
        });
        if let Err(error) = self.save_state(&state) {
            restore_previous(exe)?;
            return Err(error.into());
        }
        Ok(())
    }

    /// Call first thing in `main`. Rolls back an update that keeps failing.
    pub fn on_startup(&self, exe: &Path) -> StartupAction {
        let mut state = self.state();
        let Some(pending) = state.pending.as_mut() else {
            return StartupAction::Continue;
        };
        if pending.version != self.version {
            return StartupAction::Continue;
        }
        if pending.attempts < MAX_ATTEMPTS {
            pending.attempts += 1;
            let _ = self.save_state(&state);
            return StartupAction::Continue;
        }
        if restore_previous(exe).is_err() {
            return StartupAction::Continue;
        }
        state.blocked.push(self.version.clone());
        state.pending = None;
        let _ = self.save_state(&state);
        StartupAction::RestartPrevious
    }

    /// Call once the window is up.
    pub fn startup_succeeded(&self) {
        let mut state = self.state();
        if state
            .pending
            .as_ref()
            .is_some_and(|p| p.version == self.version)
        {
            state.pending = None;
            let _ = self.save_state(&state);
        }
    }

    pub fn available<'a>(&self, manifest: &'a Manifest, device_code: &str) -> Option<&'a Release> {
        let state = self.state();
        manifest.update_for_device(
            self.product,
            &self.version,
            &state.install_id,
            &state.blocked,
            device_code,
        )
    }

    /// Public key activation codes must verify against: the rotated
    /// main key once a recovery rotation installed one, else the
    /// embedded main key.
    pub fn activation_public_key(&self) -> String {
        self.state()
            .rotated_public_key
            .filter(|key| !key.trim().is_empty())
            .unwrap_or_else(|| PUBLIC_KEY.trim().to_owned())
    }

    /// Feedback kept locally while no server is configured (or the
    /// send failed), flushed once a server endpoint appears.
    pub fn stash_feedback(&self, feedback: &Feedback) -> std::io::Result<()> {
        let mut pending = self.pending_feedback();
        pending.push(feedback.clone());
        self.write(
            "feedback-outbox.json",
            &serde_json::to_vec_pretty(&pending)?,
        )
    }

    pub fn pending_feedback(&self) -> Vec<Feedback> {
        std::fs::read(self.directory.join("feedback-outbox.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn clear_feedback_outbox(&self) {
        let _ = std::fs::remove_file(self.directory.join("feedback-outbox.json"));
    }

    /// Crash reports kept locally while no server is configured
    /// (or the send failed), flushed once a server endpoint
    /// appears. Same outbox pattern as feedback.
    pub fn stash_crash(&self, report: &CrashReport) -> std::io::Result<()> {
        let mut pending = self.pending_crash();
        pending.push(report.clone());
        self.write("crash-outbox.json", &serde_json::to_vec_pretty(&pending)?)
    }

    pub fn pending_crash(&self) -> Vec<CrashReport> {
        std::fs::read(self.directory.join("crash-outbox.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn clear_crash_outbox(&self) {
        let _ = std::fs::remove_file(self.directory.join("crash-outbox.json"));
    }
}

fn download(url: &str, limit: u64, timeout: Duration) -> Result<Vec<u8>, ClientError> {
    download_with_progress(url, limit, timeout, &|_| {})
}

/// Chunked download reporting cumulative bytes read, so the update
/// popup can show a real progress bar instead of a spinner. The
/// size limit is enforced exactly as before.
fn download_with_progress(
    url: &str,
    limit: u64,
    timeout: Duration,
    progress: &(dyn Fn(u64) + Send + Sync),
) -> Result<Vec<u8>, ClientError> {
    let offline = |e: ureq::Error| ClientError::Offline(e.to_string());
    let response = ureq::get(url)
        .config()
        .proxy(server_proxy())
        .timeout_global(Some(timeout))
        .https_only(true)
        .build()
        .call()
        .map_err(offline)?;
    let mut reader = response.into_body().into_reader().take(limit + 1);
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 64 * 1024];
    loop {
        let read = reader.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..read]);
        if bytes.len() as u64 > limit {
            return Err(ClientError::Corrupt);
        }
        progress(bytes.len() as u64);
    }
    Ok(bytes)
}

/// HTTPS GET with a size limit.
pub fn http_get(url: &str, limit: u64) -> Result<Vec<u8>, ClientError> {
    download(url, limit, Duration::from_secs(20))
}

fn matches(bytes: &[u8], artifact: &Artifact) -> bool {
    bytes.len() as u64 == artifact.size && blake3::hash(bytes).to_hex().as_str() == artifact.blake3
}

/// Tries each mirror until one delivers the signed content,
/// reporting `(downloaded, artifact.size)` as bytes arrive. Each
/// mirror attempt restarts the count from zero.
fn fetch_with_progress(
    artifact: &Artifact,
    progress: &(dyn Fn(u64, u64) + Send + Sync),
) -> Result<Vec<u8>, ClientError> {
    let mut last = ClientError::Offline(t("没有下载地址").into());
    for url in &artifact.urls {
        progress(0, artifact.size);
        match download_with_progress(
            url,
            artifact.size.min(BINARY_LIMIT),
            Duration::from_secs(600),
            &|downloaded| progress(downloaded.min(artifact.size), artifact.size),
        ) {
            Ok(bytes) if matches(&bytes, artifact) => {
                progress(artifact.size, artifact.size);
                return Ok(bytes);
            }
            Ok(_) => last = ClientError::Corrupt,
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn apply_delta(old: &[u8], patch: &[u8], target: &Artifact) -> Result<Vec<u8>, ClientError> {
    let patcher = qbsdiff::Bspatch::new(patch)?;
    if patcher.hint_target_size() != target.size || target.size > BINARY_LIMIT {
        return Err(ClientError::Corrupt);
    }
    let mut new = Vec::with_capacity(target.size as usize);
    patcher.apply(old, &mut new)?;
    if matches(&new, target) {
        Ok(new)
    } else {
        Err(ClientError::Corrupt)
    }
}

/// One user feedback message. Sent only when the user presses send;
/// carries the device code and version so the publisher can reply
/// to / target that device, nothing else.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Feedback {
    pub device_code: String,
    pub version: String,
    pub body: String,
    #[serde(default)]
    pub contact: String,
    pub sent_at_ms: u64,
}

/// A reporting/feedback endpoint must be https (plain http only for
/// a local test server), with a real host.
pub fn endpoint_ok(endpoint: &str) -> bool {
    let endpoint = endpoint.trim().trim_end_matches('/');
    if !valid_link_url(endpoint) {
        return false;
    }
    let lower = endpoint.to_ascii_lowercase();
    lower.starts_with("https://")
        || lower.starts_with("http://localhost")
        || lower.starts_with("http://127.0.0.1")
}

fn post_json(url: &str, payload: &serde_json::Value) -> Result<(), ClientError> {
    post_json_value(url, payload).map(|_| ())
}

fn post_json_value(
    url: &str,
    payload: &serde_json::Value,
) -> Result<serde_json::Value, ClientError> {
    post_json_value_inner(url, payload, true)
}

/// Like [`post_json_value`] but HTTP error statuses still return
/// the body: endpoints whose failures carry a human-readable
/// `error` field (redeem) need it instead of a bare status code.
fn post_json_value_any_status(
    url: &str,
    payload: &serde_json::Value,
) -> Result<serde_json::Value, ClientError> {
    post_json_value_inner(url, payload, false)
}

fn post_json_value_inner(
    url: &str,
    payload: &serde_json::Value,
    status_as_error: bool,
) -> Result<serde_json::Value, ClientError> {
    let body = serde_json::to_vec(payload).map_err(|_| ClientError::Corrupt)?;
    let response = ureq::post(url)
        .config()
        .proxy(server_proxy())
        .timeout_global(Some(Duration::from_secs(30)))
        .https_only(url.starts_with("https://"))
        .http_status_as_error(status_as_error)
        .build()
        .header("content-type", "application/json")
        .send(&body[..])
        .map_err(|e| ClientError::Offline(e.to_string()))?;
    let mut bytes = Vec::new();
    response
        .into_body()
        .into_reader()
        .take((1 << 20) + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > 1 << 20 {
        return Err(ClientError::Corrupt);
    }
    if bytes.is_empty() {
        return Ok(serde_json::Value::Null);
    }
    serde_json::from_slice(&bytes).map_err(|_| ClientError::Corrupt)
}

/// `YYYY-MM-DD HH:MM` in UTC for a unix-ms timestamp (ban expiry,
/// last-seen, license dates). Civil-from-days conversion, no chrono.
pub fn format_unix_ms(at_ms: u64) -> String {
    let secs = at_ms / 1000;
    let days = (secs / 86_400) as i64;
    let day_secs = secs % 86_400;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        day_secs / 3600,
        (day_secs % 3600) / 60
    )
}

/// Human system description for the admin device list, e.g.
/// `Windows 11 23H2 (build 22631)`. Read once from the registry on
/// Windows; the raw hardware serials behind the device code are
/// never part of this.
pub fn os_description() -> String {
    static OS: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    OS.get_or_init(|| {
        #[cfg(windows)]
        {
            let key = r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion";
            let name = reg_value(key, "ProductName").unwrap_or_else(|| "Windows".into());
            let display = reg_value(key, "DisplayVersion").unwrap_or_default();
            let build = reg_value(key, "CurrentBuild").unwrap_or_default();
            let mut out = name;
            if !display.is_empty() && !out.contains(&display) {
                out.push(' ');
                out.push_str(&display);
            }
            if !build.is_empty() {
                out.push_str(&format!(" (build {build})"));
            }
            out
        }
        #[cfg(not(windows))]
        {
            format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)
        }
    })
    .clone()
}

#[cfg(windows)]
fn reg_value(key: &str, value: &str) -> Option<String> {
    use std::os::windows::process::CommandExt as _;
    let mut command = std::process::Command::new("reg");
    command.args(["query", key, "/v", value]);
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let output = command.output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let line = text.lines().find(|line| line.contains(value))?;
    let raw = line.split("REG_SZ").nth(1)?.trim();
    (!raw.is_empty()).then(|| raw.to_owned())
}

/// System timezone as an IANA name (`Asia/Shanghai`), mapped from
/// the Windows registry `TimeZoneKeyName` for the zones users
/// actually run; unmapped names are sent as-is and the server only
/// compares names that look IANA. Empty when unknown. Sent with
/// the heartbeat as one suspected-proxy signal (the server marks,
/// never auto-bans, on a mismatch with the IP's timezone).
pub fn local_timezone() -> String {
    static TZ: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TZ.get_or_init(|| {
        if let Ok(tz) = std::env::var("TZ")
            && tz.contains('/')
        {
            return tz.trim().trim_start_matches(':').to_owned();
        }
        #[cfg(windows)]
        {
            let key = r"HKLM\SYSTEM\CurrentControlSet\Control\TimeZoneInformation";
            if let Some(name) = reg_value(key, "TimeZoneKeyName") {
                return windows_tz_to_iana(&name).map(str::to_owned).unwrap_or(name);
            }
        }
        String::new()
    })
    .clone()
}

/// Current local UTC offset in minutes (east positive, e.g. 480
/// for UTC+8), from the Windows `ActiveTimeBias` registry value.
/// `None` when it cannot be read; the server then skips the
/// offset half of the timezone check.
pub fn local_tz_offset_min() -> Option<i32> {
    static OFFSET: std::sync::OnceLock<Option<i32>> = std::sync::OnceLock::new();
    *OFFSET.get_or_init(|| {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            let mut command = std::process::Command::new("reg");
            command.args([
                "query",
                r"HKLM\SYSTEM\CurrentControlSet\Control\TimeZoneInformation",
                "/v",
                "ActiveTimeBias",
            ]);
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            if let Ok(output) = command.output() {
                let text = String::from_utf8_lossy(&output.stdout);
                // "    ActiveTimeBias    REG_DWORD    0xffffffe0"
                // Bias is minutes to add to local time to get UTC,
                // so the east-positive offset is its negation.
                if let Some(hex) = text
                    .lines()
                    .find(|line| line.contains("ActiveTimeBias"))
                    .and_then(|line| line.split_whitespace().last())
                    .and_then(|value| value.strip_prefix("0x"))
                    && let Ok(bias) = i32::from_str_radix(hex, 16)
                {
                    return Some(-bias);
                }
            }
        }
        None
    })
}

/// Windows timezone key names → IANA, for the zones that cover
/// nearly every install. Anything else is sent unmapped.
#[cfg(any(windows, test))]
fn windows_tz_to_iana(name: &str) -> Option<&'static str> {
    Some(match name.trim() {
        "China Standard Time" => "Asia/Shanghai",
        "Taipei Standard Time" => "Asia/Taipei",
        "Hong Kong Standard Time" => "Asia/Hong_Kong",
        "Singapore Standard Time" => "Asia/Singapore",
        "Tokyo Standard Time" => "Asia/Tokyo",
        "Korea Standard Time" => "Asia/Seoul",
        "India Standard Time" => "Asia/Kolkata",
        "SE Asia Standard Time" => "Asia/Bangkok",
        "W. Europe Standard Time" => "Europe/Berlin",
        "Central Europe Standard Time" => "Europe/Budapest",
        "Romance Standard Time" => "Europe/Paris",
        "GMT Standard Time" => "Europe/London",
        "UTC" => "UTC",
        "Russian Standard Time" => "Europe/Moscow",
        "Turkey Standard Time" => "Europe/Istanbul",
        "Arab Standard Time" => "Asia/Riyadh",
        "AUS Eastern Standard Time" => "Australia/Sydney",
        "New Zealand Standard Time" => "Pacific/Auckland",
        "Eastern Standard Time" => "America/New_York",
        "Central Standard Time" => "America/Chicago",
        "Mountain Standard Time" => "America/Denver",
        "Pacific Standard Time" => "America/Los_Angeles",
        "Alaskan Standard Time" => "America/Anchorage",
        "Hawaiian Standard Time" => "Pacific/Honolulu",
        "E. South America Standard Time" => "America/Sao_Paulo",
        "Argentina Standard Time" => "America/Argentina/Buenos_Aires",
        "South Africa Standard Time" => "Africa/Johannesburg",
        "Egypt Standard Time" => "Africa/Cairo",
        _ => return None,
    })
}

/// Self-integrity verdict, computed at startup and reported with
/// every heartbeat so the admin device list can flag suspected
/// tampering. This raises the bar; it is not proof — a determined
/// attacker can patch the check itself out, which is exactly why
/// the verdict is reported to the server instead of only enforced
/// locally.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum IntegrityStatus {
    /// Exe hash matches a signed-manifest release artifact.
    Ok,
    /// The running version IS in the signed manifest but the exe
    /// hash matches no signed release of it: suspected tampering
    /// (or a corrupted install). The host restricts use and
    /// tells the user to reinstall from the official source.
    Mismatch,
    /// Release build whose version is not in the signed manifest
    /// at all (self-compiled / pre-release): not an official
    /// build, but NOT tampering. The host only notes it and
    /// never restricts use; the admin list shows it separately
    /// from suspected tampering.
    Unofficial,
    /// No signed manifest / no matching release / unreadable exe:
    /// no verdict, never treated as tampering.
    #[default]
    Unknown,
    /// Development (debug) build: deliberately not checked, so
    /// local builds are never flagged.
    Skipped,
}

impl IntegrityStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Mismatch => "mismatch",
            Self::Unofficial => "unofficial",
            Self::Unknown => "unknown",
            Self::Skipped => "skipped",
        }
    }
}

/// Verifies the running exe against the signed update manifest:
/// the release artifacts in the manifest already carry the
/// publisher-signed blake3 of every shipped exe (the same hashes
/// update downloads are verified against), so no separate
/// integrity list or Authenticode certificate is needed — and
/// none is configured, so this hash check is the whole mechanism
/// until the publisher buys a code-signing certificate.
///
/// Matching *any* release of this product counts as Ok, not just
/// the running version: right after an update installs, the exe
/// on disk is the new build while the old one is still running,
/// and that must not read as tampering. Debug builds skip, and
/// anything undecidable is Unknown rather than Mismatch, so a
/// missing/stale manifest never falsely accuses an install.
///
/// A release build whose version is absent from the manifest is
/// Unofficial (self-compiled / pre-release), never Mismatch:
/// only a version the publisher actually signed, with a hash
/// that matches none of its signed artifacts, is tampering.
pub fn verify_integrity(
    exe: &Path,
    manifest: &Manifest,
    product: Product,
    running_version: &Version,
    debug_build: bool,
) -> IntegrityStatus {
    if debug_build {
        return IntegrityStatus::Skipped;
    }
    let releases = match product {
        Product::Editor => &manifest.editor,
        Product::Admin => &manifest.admin,
    };
    if releases.is_empty() {
        return IntegrityStatus::Unknown;
    }
    let Ok(bytes) = std::fs::read(exe) else {
        return IntegrityStatus::Unknown;
    };
    let hash = blake3::hash(&bytes).to_hex().to_string();
    if releases.iter().any(|release| {
        release.artifact.size == bytes.len() as u64 && release.artifact.blake3 == hash
    }) {
        IntegrityStatus::Ok
    } else if releases
        .iter()
        .any(|release| &release.version == running_version)
    {
        IntegrityStatus::Mismatch
    } else {
        IntegrityStatus::Unofficial
    }
}

/// Offline grace for activation: at most this long without a
/// successful license heartbeat before online re-verification is
/// required (basic features keep working regardless).
pub const LICENSE_OFFLINE_GRACE_MS: u64 = 7 * 24 * 60 * 60 * 1000;
/// Local clock may lag known server time by this much (timezone
/// edits, NTP drift) before it counts as tampering/rollback.
const CLOCK_TOLERANCE_MS: u64 = 5 * 60 * 1000;
/// A heartbeat this recent anchors time to the server via the
/// monotonic clock, whatever the local wall clock says.
const SERVER_ANCHOR_FRESH_MS: u64 = 10 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LicenseTimeError {
    /// Local time rolled back behind known server time or behind
    /// the last heartbeat: expiry cannot be trusted offline.
    ClockAnomaly,
    /// More than the offline grace since the last server contact
    /// (or since the code was first seen, if never online).
    GraceExpired,
}

/// Decides the effective "now" for activation expiry, anchored to
/// server time so changing the system clock cannot extend a
/// license:
///
/// - With a fresh heartbeat, effective time is the server time plus
///   monotonic elapsed time since it arrived — the local wall clock
///   is ignored entirely.
/// - Offline, effective time is at least the last known server
///   time; a local clock rolled back behind that, or behind the
///   local reading at the last heartbeat, is a `ClockAnomaly`
///   requiring online re-verification. Jumping the clock forward
///   only makes expiry/grace arrive sooner, never later.
/// - More than [`LICENSE_OFFLINE_GRACE_MS`] since the last server
///   time (or since the code was first seen when it has never been
///   online, `grace_start_ms`) is `GraceExpired`.
pub fn license_time_verdict(
    local_now_ms: u64,
    last_server_time_ms: u64,
    last_heartbeat_local_ms: u64,
    server_anchor_age_ms: Option<u64>,
    grace_start_ms: u64,
    license_duration_ms: Option<u64>,
) -> Result<u64, LicenseTimeError> {
    // A short code (1 hour … 30 days) never gets a grace longer
    // than its own duration.
    let grace_ms = license_duration_ms
        .map(|duration| duration.min(LICENSE_OFFLINE_GRACE_MS))
        .unwrap_or(LICENSE_OFFLINE_GRACE_MS);
    let anchor_fresh = server_anchor_age_ms.is_some_and(|age| age <= SERVER_ANCHOR_FRESH_MS)
        && last_server_time_ms > 0;
    let effective = if anchor_fresh {
        last_server_time_ms + server_anchor_age_ms.unwrap_or(0)
    } else if last_server_time_ms > 0 {
        let elapsed_local = local_now_ms.saturating_sub(last_heartbeat_local_ms);
        local_now_ms.max(last_server_time_ms + elapsed_local)
    } else {
        local_now_ms
    };
    if anchor_fresh {
        return Ok(effective);
    }
    if last_server_time_ms > 0 {
        if local_now_ms + CLOCK_TOLERANCE_MS < last_server_time_ms
            || local_now_ms + CLOCK_TOLERANCE_MS < last_heartbeat_local_ms
        {
            return Err(LicenseTimeError::ClockAnomaly);
        }
        // Grace runs from the later of the last server contact
        // and this code's first sighting: a fresh code entered
        // long after the last successful heartbeat (offline, or
        // a short 1-hour code entered >1h after it) must not be
        // born grace-expired — it would be refused before it is
        // even saved, so no heartbeat could ever carry it and
        // the code could never activate. `grace_start_ms` is
        // clamped to local now so a future-dated start cannot
        // push the deadline out, and the rollback checks above
        // still anchor against known server time.
        let grace_anchor = last_server_time_ms.max(grace_start_ms.min(local_now_ms));
        if effective > grace_anchor + grace_ms {
            return Err(LicenseTimeError::GraceExpired);
        }
    } else if grace_start_ms > 0 {
        if local_now_ms + CLOCK_TOLERANCE_MS < grace_start_ms {
            return Err(LicenseTimeError::ClockAnomaly);
        }
        if effective > grace_start_ms + grace_ms {
            return Err(LicenseTimeError::GraceExpired);
        }
    }
    Ok(effective)
}

/// One license heartbeat. This is authorization traffic, not the
/// optional usage report: it carries only what ban/activation
/// enforcement and the admin device list need (device code, version,
/// system, license id) — never document content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Heartbeat {
    pub device_code: String,
    pub version: String,
    pub product: String,
    pub os: String,
    pub arch: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub license_id: String,
    /// System timezone (IANA name when mappable) + current UTC
    /// offset in minutes. The server compares them with the IP's
    /// timezone as one suspected-proxy signal (marking only).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub timezone: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tz_offset_min: Option<i32>,
    /// Self-integrity verdict: ok / mismatch / unknown / skipped
    /// (see [`IntegrityStatus`]). Reported so the admin device
    /// list can flag suspected tampering.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub integrity: String,
    /// Anonymous feature-usage counts since the last heartbeat
    /// (feature id -> count only). Empty when the user's usage
    /// statistics switch is off — then nothing is counted at all.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub usage: std::collections::BTreeMap<String, u64>,
    /// Hash of the blacklist this client already holds; the
    /// server answers the full list only when it changed.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub blacklist_hash: String,
}

/// One A/B experiment assignment from the heartbeat answer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExperimentAssignment {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub feature: String,
    #[serde(default)]
    pub bucket: u64,
    /// "a" (control) or "b" (experiment group).
    #[serde(default)]
    pub variant: String,
    #[serde(default)]
    pub percent: u64,
}

/// One feedback ticket as the client sees it (own device only).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketInfo {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub body: String,
    /// open / doing / resolved / closed.
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub reply: String,
    #[serde(default)]
    pub sent_at_ms: u64,
    #[serde(default)]
    pub updated_ms: u64,
}

/// One shared-blacklist entry. Two sources, two shapes:
/// the heartbeat delta carries only `device_code_hash` +
/// `until_ms` (the server no longer sends other devices'
/// codes or ban notes to every client), while a signed
/// blacklist export file still carries the plaintext
/// `device_code`/`note` the publisher exported. Matching
/// accepts either (see [`blacklist_ban`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlacklistShareEntry {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub device_code: String,
    /// `sha256("eirvan-blacklist:" + device_code)` hex, as
    /// sent by the heartbeat delta.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub device_code_hash: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    #[serde(default)]
    pub created_ms: u64,
    #[serde(default)]
    pub until_ms: Option<u64>,
}

/// The blacklist hash of a device code, exactly as the server
/// computes it for the heartbeat delta:
/// `sha256("eirvan-blacklist:" + device_code)` in hex. Device
/// codes are canonical uppercase, so the input is trimmed and
/// uppercased first — the same code typed in lower case still
/// hashes to the server's value.
pub fn blacklist_device_hash(device_code: &str) -> String {
    use sha2::Digest as _;
    let normalized = device_code.trim().to_ascii_uppercase();
    hex::encode(sha2::Sha256::digest(
        format!("eirvan-blacklist:{normalized}").as_bytes(),
    ))
}

/// The ban a blacklist imposes on `device_code` right now, if
/// any: heartbeat entries match by hash, signed-export entries
/// by plaintext code; expired timed entries stop applying.
pub fn blacklist_ban(
    entries: &[BlacklistShareEntry],
    device_code: &str,
    now_ms: u64,
) -> Option<BanInfo> {
    let hash = blacklist_device_hash(device_code);
    entries
        .iter()
        .find(|entry| {
            entry.until_ms.is_none_or(|until| now_ms < until)
                && ((!entry.device_code_hash.is_empty()
                    && entry.device_code_hash.eq_ignore_ascii_case(&hash))
                    || (!entry.device_code.is_empty()
                        && entry.device_code.eq_ignore_ascii_case(device_code.trim())))
        })
        .map(|entry| BanInfo {
            note: entry.note.clone(),
            until_ms: entry.until_ms,
        })
}

/// Verifies a signed blacklist export (the JSON the admin app
/// downloads from `GET /admin/blacklist/export`). Returns the
/// entries and the export's public key; the caller pins the key
/// on first import and refuses later exports from another key.
/// The signature covers `signed_payload` verbatim, so JSON
/// formatting can never drift between server and client.
pub fn verify_blacklist_export(
    text: &str,
) -> Result<(Vec<BlacklistShareEntry>, String, String), ClientError> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|_| ClientError::Corrupt)?;
    if value.get("kind").and_then(serde_json::Value::as_str) != Some("eirvan-blacklist") {
        return Err(ClientError::Corrupt);
    }
    let payload = value
        .get("signed_payload")
        .and_then(serde_json::Value::as_str)
        .ok_or(ClientError::Corrupt)?;
    let public_key = value
        .get("public_key")
        .and_then(serde_json::Value::as_str)
        .ok_or(ClientError::Corrupt)?;
    let signature = value
        .get("signature")
        .and_then(serde_json::Value::as_str)
        .ok_or(ClientError::Corrupt)?;
    let key_bytes = base64_decode(public_key).ok_or(ClientError::Corrupt)?;
    let key_array: [u8; 32] = key_bytes.try_into().map_err(|_| ClientError::Corrupt)?;
    let key =
        ed25519_dalek::VerifyingKey::from_bytes(&key_array).map_err(|_| ClientError::Corrupt)?;
    let sig_bytes = base64_decode(signature).ok_or(ClientError::Corrupt)?;
    let sig_array: [u8; 64] = sig_bytes.try_into().map_err(|_| ClientError::Corrupt)?;
    let sig = ed25519_dalek::Signature::from_bytes(&sig_array);
    use ed25519_dalek::Verifier as _;
    key.verify(payload.as_bytes(), &sig)
        .map_err(|_| ClientError::Corrupt)?;
    let payload_value: serde_json::Value =
        serde_json::from_str(payload).map_err(|_| ClientError::Corrupt)?;
    let entries: Vec<BlacklistShareEntry> =
        serde_json::from_value(payload_value.get("entries").cloned().unwrap_or_default())
            .map_err(|_| ClientError::Corrupt)?;
    let hash = payload_value
        .get("hash")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned();
    Ok((entries, public_key.to_owned(), hash))
}

/// Standard + URL-safe base64, padding optional (JWK x is
/// base64url without padding; the export signature is standard).
fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut values = Vec::with_capacity(text.len());
    for ch in text.chars() {
        let v = match ch {
            'A'..='Z' => ch as u32 - 'A' as u32,
            'a'..='z' => ch as u32 - 'a' as u32 + 26,
            '0'..='9' => ch as u32 - '0' as u32 + 52,
            '+' | '-' => 62,
            '/' | '_' => 63,
            '=' => break,
            _ => return None,
        };
        values.push(v);
    }
    let mut out = Vec::with_capacity(values.len() * 3 / 4);
    for chunk in values.chunks(4) {
        if chunk.len() < 2 {
            return None;
        }
        let n = chunk.iter().fold(0u32, |acc, v| (acc << 6) | v) << (6 * (4 - chunk.len()));
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    Some(out)
}

/// The backend's answer to a heartbeat.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LicenseStatus {
    pub banned: bool,
    pub ban_note: String,
    pub ban_until_ms: Option<u64>,
    pub activation_revoked: bool,
    pub server_time_ms: u64,
    /// Publisher-configured heartbeat cadence in seconds
    /// (0 = old worker that does not send it; keep current).
    pub heartbeat_interval_sec: u64,
    /// Region service policy verdict: true while this device's
    /// IP region is outside the publisher's service area.
    pub region_blocked: bool,
    pub region_message: String,
    /// Account verdict when the heartbeat carried a session
    /// token (`account_present` false = old worker / logged out).
    pub account_present: bool,
    pub account_banned: bool,
    pub account_ban_note: String,
    pub account_entitled: bool,
    pub account_permanent: bool,
    pub account_expires_ms: Option<u64>,
    pub account_session_invalid: bool,
    /// Active server announcements (newest first, <=5).
    pub announcements: Vec<ServerAnnouncement>,
    /// Unread publisher replies to this device's feedback.
    pub feedback_replies: Vec<FeedbackReply>,
    /// Forced upgrade: this build is below the publisher's
    /// minimum version.
    pub force_update: bool,
    pub min_version: String,
    pub force_update_message: String,
    /// Gray release: percentage + whether this device is in.
    pub update_rollout_percent: u64,
    pub update_rollout_hit: bool,
    /// True when the answer carried any entitlement field
    /// (`trial_until_ms` / `trial_days_left` / `support` /
    /// `feature_overrides` / `paid`). Only then does the host
    /// replace its persisted entitlement snapshot; an older
    /// worker that sends none of them must not wipe a trial or
    /// support contacts the client already knows.
    pub entitlements_present: bool,
    /// Trial expiry (unix ms) and/or server-computed days left.
    /// An unexpired trial unlocks pro features like an
    /// activation code (see [`trial_active`]).
    pub trial_until_ms: Option<u64>,
    pub trial_days_left: Option<i64>,
    /// Server-side paid entitlement for this device (e.g. after
    /// redeeming a code); counts as activated.
    pub paid: bool,
    /// Publisher support contacts to show in help/settings.
    pub support: SupportInfo,
    /// Per-device feature kill-switches; see
    /// [`feature_override_allows`] for the exact semantics.
    pub feature_overrides: std::collections::BTreeMap<String, bool>,
    /// A/B assignments for this device. `None` = the answer
    /// carried no `experiments` field at all (old worker: keep
    /// the persisted assignments); `Some(empty)` = the server
    /// cleared every experiment and the local copy must go too.
    pub experiments: Option<Vec<ExperimentAssignment>>,
    /// Renewal reminder: days before expiry to remind (0 = off)
    /// and the purchase link to show. `None` = no `renewal`
    /// field in the answer (keep the persisted config);
    /// `Some((0, ""))` = the server turned reminders off.
    pub renewal: Option<(u64, String)>,
    /// Server-side grant (open-API开通) expiry, 0 = none.
    pub grant_expires_ms: u64,
    pub grant_tier: String,
    /// Blacklist content hash; `blacklist` carries the full list
    /// only when it changed since the client's hash (delta sync).
    pub blacklist_hash: String,
    pub blacklist: Option<Vec<BlacklistShareEntry>>,
    /// Own feedback tickets with status/reply (progress view).
    /// `None` = no `tickets` field (keep the local list);
    /// `Some(empty)` = the server has none and the local list
    /// must clear instead of showing stale tickets forever.
    pub tickets: Option<Vec<TicketInfo>>,
    /// Server maintenance mode (`maintenance:{enabled,message}`).
    pub maintenance_enabled: bool,
    pub maintenance_message: String,
    /// This build is disabled server-side; upgrade is forced.
    pub version_disabled: bool,
    pub version_disabled_message: String,
    /// Pending account deletion request time (0 = none).
    pub account_delete_requested_ms: u64,
    /// Account display name from the heartbeat (empty = old
    /// worker / logged out: keep the persisted one).
    pub account_username: String,
    /// Avatar hash from the heartbeat; differs from the local
    /// avatar's hash => the profile changed elsewhere and the
    /// host refetches /auth/me. `Some("")` = avatar cleared;
    /// `None` = old worker that sends no hash (keep local).
    pub account_avatar_hash: Option<String>,
    /// Entry visibility; `None` = the answer carried none (old
    /// worker: keep the persisted verdict).
    pub entry_visibility: Option<EntryVisibility>,
    /// Invite campaign (`invite:{enabled,reward_days}`).
    /// `None` = no `invite` field (old worker: keep persisted).
    pub invite: Option<(bool, u64)>,
    /// One-click activate-everyone switch
    /// (`global_activation:{enabled,updated_ms}`).
    /// `None` = no field (old worker: keep the persisted
    /// verdict); present-but-unreadable reads as off, never
    /// as on — a malformed answer must not activate everyone.
    pub global_activation: Option<(bool, u64)>,
}

impl LicenseStatus {
    pub fn ban(&self) -> Option<BanInfo> {
        self.banned.then(|| BanInfo {
            note: self.ban_note.clone(),
            until_ms: self.ban_until_ms,
        })
    }
}

fn parse_license_status(value: &serde_json::Value) -> LicenseStatus {
    LicenseStatus {
        banned: value
            .get("banned")
            .or_else(|| value.get("blacklisted"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        ban_note: value
            .get("ban_note")
            .or_else(|| value.get("note"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        ban_until_ms: value
            .get("ban_until_ms")
            .and_then(serde_json::Value::as_u64),
        activation_revoked: value
            .get("activation_revoked")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        server_time_ms: value
            .get("server_time_ms")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0),
        heartbeat_interval_sec: value
            .get("heartbeat_interval_sec")
            .and_then(serde_json::Value::as_u64)
            .and_then(valid_heartbeat_interval_sec)
            .unwrap_or(0),
        region_blocked: value
            .get("region_blocked")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        region_message: value
            .get("region_message")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        account_present: value.get("account").is_some_and(|a| !a.is_null()),
        account_banned: value
            .pointer("/account/account_banned")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        account_ban_note: value
            .pointer("/account/account_note")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        account_entitled: value
            .pointer("/account/entitled")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        account_permanent: value
            .pointer("/account/permanent")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        account_expires_ms: value
            .pointer("/account/expires_ms")
            .and_then(serde_json::Value::as_u64),
        account_session_invalid: value
            .pointer("/account/session_invalid")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        announcements: value
            .get("announcements")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default(),
        feedback_replies: value
            .get("feedback_replies")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default(),
        force_update: value
            .get("force_update")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        min_version: value
            .get("min_version")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        force_update_message: value
            .get("force_update_message")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        update_rollout_percent: value
            .get("update_rollout_percent")
            .and_then(serde_json::Value::as_u64)
            .filter(|pct| *pct <= 100)
            .unwrap_or(100),
        update_rollout_hit: value
            .get("update_rollout_hit")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true),
        entitlements_present: [
            "trial_until_ms",
            "trial_days_left",
            "support",
            "feature_overrides",
            "paid",
        ]
        .iter()
        .any(|key| value.get(key).is_some()),
        // 0 / null both mean "no trial timestamp".
        trial_until_ms: value
            .get("trial_until_ms")
            .and_then(serde_json::Value::as_u64)
            .filter(|until| *until > 0),
        trial_days_left: value.get("trial_days_left").and_then(|days| {
            days.as_i64()
                .or_else(|| days.as_f64().map(|days| days.ceil() as i64))
        }),
        paid: value
            .get("paid")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        support: SupportInfo::parse(value.get("support")),
        feature_overrides: value
            .get("feature_overrides")
            .and_then(serde_json::Value::as_object)
            .map(|overrides| {
                overrides
                    .iter()
                    .filter_map(|(feature, enabled)| {
                        // Only registered feature ids, only real
                        // booleans: a malformed entry must never
                        // widen or invent a switch.
                        (crate::FEATURES.iter().any(|(known, _)| known == feature))
                            .then(|| enabled.as_bool().map(|enabled| (feature.clone(), enabled)))
                            .flatten()
                    })
                    .collect()
            })
            .unwrap_or_default(),
        // Present-but-unreadable still counts as present (an
        // empty replacement), never as "keep the old value":
        // the server meant to replace, we just could not read it.
        experiments: value.get("experiments").map(|v| {
            if v.is_null() {
                Vec::new()
            } else {
                serde_json::from_value(v.clone()).unwrap_or_default()
            }
        }),
        renewal: value.get("renewal").map(|renewal| {
            (
                renewal
                    .get("remind_days")
                    .and_then(serde_json::Value::as_u64)
                    .filter(|days| *days <= 90)
                    .unwrap_or(0),
                renewal
                    .get("purchase_url")
                    .and_then(serde_json::Value::as_str)
                    .filter(|url| url.starts_with("https://"))
                    .unwrap_or_default()
                    .to_owned(),
            )
        }),
        grant_expires_ms: value
            .get("grant_expires_ms")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0),
        grant_tier: value
            .get("grant_tier")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        blacklist_hash: value
            .get("blacklist_hash")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        blacklist: value
            .get("blacklist")
            .filter(|v| !v.is_null())
            .and_then(|v| serde_json::from_value(v.clone()).ok()),
        tickets: value.get("tickets").map(|v| {
            if v.is_null() {
                Vec::new()
            } else {
                serde_json::from_value(v.clone()).unwrap_or_default()
            }
        }),
        maintenance_enabled: value
            .pointer("/maintenance/enabled")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        maintenance_message: value
            .pointer("/maintenance/message")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        version_disabled: value
            .get("version_disabled")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        version_disabled_message: value
            .get("version_disabled_message")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        account_delete_requested_ms: value
            .pointer("/account/delete_requested_ms")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0),
        account_username: value
            .pointer("/account/username")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        account_avatar_hash: value
            .pointer("/account/avatar_hash")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        entry_visibility: EntryVisibility::parse(value.get("entry_visibility")),
        invite: value.get("invite").filter(|v| v.is_object()).map(|invite| {
            (
                invite
                    .get("enabled")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false),
                invite
                    .get("reward_days")
                    .and_then(serde_json::Value::as_u64)
                    .filter(|days| *days <= 3650)
                    .unwrap_or(0),
            )
        }),
        global_activation: value.get("global_activation").map(|global| {
            (
                global
                    .get("enabled")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false),
                global
                    .get("updated_ms")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0),
            )
        }),
    }
}

/// Marks feedback replies read server-side so heartbeats stop
/// re-delivering them (the client keeps its local copy).
pub fn post_feedback_reply_read(
    endpoint: &str,
    device_code: &str,
    ids: &[u64],
) -> Result<(), ClientError> {
    let endpoint = endpoint.trim().trim_end_matches('/');
    if !endpoint_ok(endpoint) || ids.is_empty() {
        return Err(ClientError::Corrupt);
    }
    post_json(
        &format!("{endpoint}/feedback/reply/read"),
        &serde_json::json!({ "device_code": device_code, "ids": ids }),
    )
}

/// Sends one heartbeat to `{endpoint}/heartbeat` and returns the
/// ban/revocation verdict. Called on launch and every few minutes
/// while running, independent of the optional reporting switch.
pub fn post_heartbeat(endpoint: &str, heartbeat: &Heartbeat) -> Result<LicenseStatus, ClientError> {
    post_heartbeat_as(endpoint, heartbeat, "")
}

/// Heartbeat carrying the account session token (empty = logged
/// out): the answer then includes the account ban/entitlement
/// verdict from account-bound licenses.
pub fn post_heartbeat_as(
    endpoint: &str,
    heartbeat: &Heartbeat,
    session_token: &str,
) -> Result<LicenseStatus, ClientError> {
    let endpoint = endpoint.trim().trim_end_matches('/');
    if !endpoint_ok(endpoint) {
        return Err(ClientError::Corrupt);
    }
    let payload = serde_json::to_value(heartbeat).map_err(|_| ClientError::Corrupt)?;
    let body = serde_json::to_vec(&payload).map_err(|_| ClientError::Corrupt)?;
    let url = format!("{endpoint}/heartbeat");
    let mut request = ureq::post(&url)
        .config()
        .proxy(server_proxy())
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(30)))
        .https_only(url.starts_with("https://"))
        .build()
        .header("content-type", "application/json");
    if !session_token.is_empty() {
        request = request.header("authorization", &format!("Bearer {session_token}"));
    }
    let response = request
        .send(&body[..])
        .map_err(|e| ClientError::Offline(e.to_string()))?;
    let mut bytes = Vec::new();
    response
        .into_body()
        .into_reader()
        .take((1 << 20) + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > 1 << 20 {
        return Err(ClientError::Corrupt);
    }
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| ClientError::Corrupt)?;
    if !heartbeat_response_valid(&value) {
        // Not a confirmed heartbeat answer: apply nothing, keep
        // the last known verdict (and the pending usage counts).
        return Err(ClientError::Corrupt);
    }
    Ok(parse_license_status(&value))
}

/// A successful redeem: how many days were granted and the new
/// entitlement expiry (unix ms, 0 when the server did not say).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RedeemOutcome {
    pub granted_until_ms: u64,
    pub days: i64,
}

/// Parses a `/redeem` answer: `{ok:true, granted_until_ms, days}`
/// on success, `{error:"人话"}` (any HTTP status) on failure.
/// The error string is shown to the user as-is, so it is trimmed
/// and capped; a missing/unreadable error becomes a generic
/// human message instead of a status code.
fn parse_redeem(value: &serde_json::Value) -> Result<RedeemOutcome, String> {
    if value.get("ok").and_then(serde_json::Value::as_bool) == Some(true) {
        return Ok(RedeemOutcome {
            granted_until_ms: value
                .get("granted_until_ms")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0),
            days: value
                .get("days")
                .and_then(|days| {
                    days.as_i64()
                        .or_else(|| days.as_f64().map(|days| days.round() as i64))
                })
                .unwrap_or(0),
        });
    }
    let error = value
        .get("error")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .trim()
        .chars()
        .take(200)
        .collect::<String>();
    Err(if error.is_empty() {
        t("兑换失败，请检查兑换码后重试").to_owned()
    } else {
        error
    })
}

/// Redeems a code at `{endpoint}/redeem` for this device
/// (`email` only when the user typed one). Network failure is a
/// human message too; the caller shows either verbatim. On
/// success the caller re-heartbeats so trial/paid state refresh
/// from the server instead of trusting this answer alone.
pub fn post_redeem(
    endpoint: &str,
    code: &str,
    device_code: &str,
    email: Option<&str>,
) -> Result<RedeemOutcome, String> {
    let endpoint = endpoint.trim().trim_end_matches('/');
    if !endpoint_ok(endpoint) {
        return Err(t("服务器尚未配置，暂时无法兑换").to_owned());
    }
    let mut payload = serde_json::json!({
        "code": code.trim(),
        "device_code": device_code,
    });
    if let Some(email) = email.map(str::trim).filter(|email| !email.is_empty()) {
        payload["email"] = serde_json::Value::String(email.to_owned());
    }
    let value =
        post_json_value_any_status(&format!("{endpoint}/redeem"), &payload).map_err(|error| {
            match error {
                ClientError::Offline(_) => t("连不上服务器，请检查网络后重试").to_owned(),
                other => other.to_string(),
            }
        })?;
    parse_redeem(&value)
}

/// Outcome of an invite claim (`POST /invite/claim`): the
/// server's status word (`rewarded` / `already_claimed` /
/// `suspect`), the configured reward days, and any human
/// message to show verbatim.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InviteOutcome {
    pub status: String,
    pub rewarded: bool,
    pub reward_days: i64,
    pub message: String,
}

fn parse_invite_claim(value: &serde_json::Value) -> Result<InviteOutcome, String> {
    if value.get("ok").and_then(serde_json::Value::as_bool) == Some(true) {
        return Ok(InviteOutcome {
            status: value
                .get("status")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            rewarded: value
                .get("rewarded")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            reward_days: value
                .get("reward_days")
                .and_then(|days| {
                    days.as_i64()
                        .or_else(|| days.as_f64().map(|days| days.round() as i64))
                })
                .unwrap_or(0),
            message: value
                .get("message")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .trim()
                .chars()
                .take(200)
                .collect(),
        });
    }
    let error = value
        .get("error")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .trim()
        .chars()
        .take(200)
        .collect::<String>();
    Err(if error.is_empty() {
        t("邀请领取失败，请检查邀请人邮箱后重试").to_owned()
    } else {
        error
    })
}

/// Claims an invite reward: the inviter's account email, this
/// user's own account email and this device code. The server
/// pays each invitee once (same device/network again reads as
/// suspect and pays nothing) and extends both accounts'
/// entitlements; the caller re-heartbeats afterwards so the
/// new entitlement shows from the server verdict, not from
/// this answer alone.
pub fn post_invite_claim(
    endpoint: &str,
    inviter_email: &str,
    invitee_email: &str,
    device_code: &str,
) -> Result<InviteOutcome, String> {
    let endpoint = endpoint.trim().trim_end_matches('/');
    if !endpoint_ok(endpoint) {
        return Err(t("服务器尚未配置，暂时无法领取邀请奖励").to_owned());
    }
    let payload = serde_json::json!({
        "inviter_email": inviter_email.trim(),
        "invitee_email": invitee_email.trim(),
        "device_code": device_code,
    });
    let value = post_json_value_any_status(&format!("{endpoint}/invite/claim"), &payload).map_err(
        |error| match error {
            ClientError::Offline(_) => t("连不上服务器，请检查网络后重试").to_owned(),
            other => other.to_string(),
        },
    )?;
    parse_invite_claim(&value)
}

/// Reports device code + version to `{endpoint}/report`. The caller
/// (update UI) only calls this while the user's reporting switch is
/// on; nothing is sent otherwise.
pub fn post_report(
    endpoint: &str,
    device_code: &str,
    version: &Version,
) -> Result<(), ClientError> {
    let endpoint = endpoint.trim().trim_end_matches('/');
    if !endpoint_ok(endpoint) {
        return Err(ClientError::Corrupt);
    }
    post_json(
        &format!("{endpoint}/report"),
        &serde_json::json!({
            "device_code": device_code,
            "version": version.to_string(),
            "product": "editor",
            "os": os_description(),
            "arch": std::env::consts::ARCH,
            "timezone": local_timezone(),
            "tz_offset_min": local_tz_offset_min(),
        }),
    )
}

/// One crash report: the newest crash log text plus device code
/// and version. Sent only when the user presses 一键发送 in
/// settings; the panic hook itself never sends anything.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrashReport {
    pub device_code: String,
    pub version: String,
    /// Crash log text (tail-capped by the caller).
    pub log: String,
    pub sent_at_ms: u64,
}

/// Sends one crash report to `{endpoint}/crash` — the reserved
/// crash-report endpoint beside `{endpoint}/feedback`.
pub fn post_crash(endpoint: &str, report: &CrashReport) -> Result<(), ClientError> {
    let endpoint = endpoint.trim().trim_end_matches('/');
    if !endpoint_ok(endpoint) {
        return Err(ClientError::Corrupt);
    }
    let payload = serde_json::to_value(report).map_err(|_| ClientError::Corrupt)?;
    post_json(&format!("{endpoint}/crash"), &payload)
}

/// Sends one feedback message to `{endpoint}/feedback`.
pub fn post_feedback(endpoint: &str, feedback: &Feedback) -> Result<(), ClientError> {
    let endpoint = endpoint.trim().trim_end_matches('/');
    if !endpoint_ok(endpoint) {
        return Err(ClientError::Corrupt);
    }
    let payload = serde_json::to_value(feedback).map_err(|_| ClientError::Corrupt)?;
    post_json(&format!("{endpoint}/feedback"), &payload)
}

/// Fetches this device's feedback tickets (status + publisher
/// reply) from `{endpoint}/tickets?device=…`.
pub fn fetch_tickets(endpoint: &str, device_code: &str) -> Result<Vec<TicketInfo>, ClientError> {
    let endpoint = endpoint.trim().trim_end_matches('/');
    if !endpoint_ok(endpoint) {
        return Err(ClientError::Corrupt);
    }
    let url = format!(
        "{endpoint}/tickets?device={}",
        device_code.trim().to_uppercase()
    );
    let bytes = http_get(&url, 1 << 20)?;
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| ClientError::Corrupt)?;
    Ok(value
        .get("tickets")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delta_reproduces_the_target() {
        let old = vec![1u8; 4096];
        let mut new = old.clone();
        new.extend_from_slice(b"new feature");
        let mut patch = Vec::new();
        qbsdiff::Bsdiff::new(&old, &new)
            .compare(std::io::Cursor::new(&mut patch))
            .unwrap();
        let target = Artifact {
            size: new.len() as u64,
            blake3: blake3::hash(&new).to_hex().to_string(),
            urls: vec![],
        };
        assert_eq!(apply_delta(&old, &patch, &target).unwrap(), new);
    }

    #[test]
    fn old_state_file_without_deleted_announcements_still_loads() {
        // State as written before deleted_announcements existed: the
        // new field defaults instead of discarding install_id etc.
        let old = br#"{"install_id":"abc","last_sequence":3,"read_announcements":[1,2],"blocked":[],"pending":null}"#;
        let state: State = serde_json::from_slice(old).unwrap();
        assert_eq!(state.install_id, "abc");
        assert_eq!(state.read_announcements, vec![1, 2]);
        assert!(state.deleted_announcements.is_empty());
    }

    #[test]
    fn entitlement_snapshot_round_trips_in_state() {
        let state = State {
            install_id: "abc".into(),
            trial_until_ms: Some(1_700_086_400_000),
            trial_days_left: Some(1),
            paid: true,
            global_activation_enabled: true,
            global_activation_updated_ms: 1_700_000_000_000,
            support: SupportInfo {
                qq: "12345".into(),
                ..SupportInfo::default()
            },
            feature_overrides: [("history".to_owned(), false)].into_iter().collect(),
            ..State::default()
        };
        let bytes = serde_json::to_vec(&state).unwrap();
        let back: State = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back.trial_until_ms, state.trial_until_ms);
        assert_eq!(back.trial_days_left, Some(1));
        assert!(back.paid);
        assert!(back.global_activation_enabled);
        assert_eq!(back.global_activation_updated_ms, 1_700_000_000_000);
        assert_eq!(back.support.qq, "12345");
        assert_eq!(back.feature_overrides.get("history"), Some(&false));
        // Empty snapshot stays out of the file (old readers and
        // diffs stay clean) and still loads as empty.
        let empty = serde_json::to_string(&State::default()).unwrap();
        assert!(!empty.contains("trial_until_ms") && !empty.contains("support"));
        assert!(!empty.contains("global_activation_enabled"));
    }

    #[test]
    fn endpoint_rules_and_feedback_outbox() {
        assert!(endpoint_ok("https://example.com"));
        assert!(endpoint_ok("https://example.com/"));
        assert!(endpoint_ok("http://localhost:8080"));
        assert!(!endpoint_ok("http://example.com"));
        assert!(!endpoint_ok("example.com"));
        assert!(!endpoint_ok(""));
        let dir = tempfile::tempdir().unwrap();
        let client = Client::at(
            Product::Editor,
            Version::new(0, 1, 0),
            dir.path().join("state"),
        );
        assert!(client.pending_feedback().is_empty());
        let feedback = Feedback {
            device_code: "E-AAAA".into(),
            version: "0.1.0".into(),
            body: "hi".into(),
            contact: String::new(),
            sent_at_ms: 1,
        };
        client.stash_feedback(&feedback).unwrap();
        assert_eq!(client.pending_feedback(), vec![feedback]);
        client.clear_feedback_outbox();
        assert!(client.pending_feedback().is_empty());
    }

    #[test]
    fn license_status_parses_ban_and_revocation() {
        let status = parse_license_status(&serde_json::json!({
            "ok": true, "banned": true, "ban_note": "abuse",
            "ban_until_ms": 12345, "activation_revoked": true,
            "server_time_ms": 999, "heartbeat_interval_sec": 900,
            "region_blocked": true, "region_message": "该地区暂未开放",
        }));
        assert_eq!(status.heartbeat_interval_sec, 900);
        assert!(status.region_blocked && status.region_message == "该地区暂未开放");
        let extra = parse_license_status(&serde_json::json!({
            "announcements": [{"id": 3, "title": "维护", "body": "今晚", "popup": true}],
            "feedback_replies": [{"id": 9, "body": "原反馈", "reply": "已修", "reply_ms": 5}],
            "force_update": true, "min_version": "0.2.0",
            "force_update_message": "请升级",
            "update_rollout_percent": 10, "update_rollout_hit": false
        }));
        assert_eq!(extra.announcements[0].title, "维护");
        assert_eq!(extra.feedback_replies[0].reply, "已修");
        assert!(extra.force_update && !extra.update_rollout_hit);
        // Old worker: no extras, rollout defaults to everyone.
        let old_extra = parse_license_status(&serde_json::json!({ "ok": true }));
        assert!(old_extra.announcements.is_empty() && old_extra.update_rollout_hit);
        assert_eq!(old_extra.update_rollout_percent, 100);
        assert!(status.banned && status.activation_revoked);
        assert_eq!(
            status.ban(),
            Some(BanInfo {
                note: "abuse".into(),
                until_ms: Some(12345)
            })
        );
        assert!(status.ban().unwrap().is_active(12344));
        assert!(!status.ban().unwrap().is_active(12345));
        // Older worker shape still parses.
        let old = parse_license_status(&serde_json::json!({
            "ok": true, "blacklisted": true, "note": "old"
        }));
        assert!(old.banned && old.ban_note == "old" && old.ban_until_ms.is_none());
        let gated = parse_license_status(&serde_json::json!({
            "ok": true,
            "maintenance": {"enabled": true, "message": "今晚维护"},
            "version_disabled": true,
            "version_disabled_message": "此版本已停用，请升级",
            "account": {"delete_requested_ms": 777},
        }));
        assert!(gated.maintenance_enabled && gated.maintenance_message == "今晚维护");
        assert!(gated.version_disabled);
        assert_eq!(gated.version_disabled_message, "此版本已停用，请升级");
        assert_eq!(gated.account_delete_requested_ms, 777);
        let clean = parse_license_status(&serde_json::json!({"ok": true}));
        assert!(!clean.banned && clean.ban().is_none() && !clean.region_blocked);
        assert_eq!(clean.heartbeat_interval_sec, 0);
        assert!(!clean.maintenance_enabled && !clean.version_disabled);
        assert_eq!(clean.account_delete_requested_ms, 0);
        // Out-of-range intervals are ignored, not clamped into a
        // cadence the publisher never asked for.
        for bad in [0, 29, 3601, 86_400] {
            let status = parse_license_status(&serde_json::json!({"heartbeat_interval_sec": bad}));
            assert_eq!(status.heartbeat_interval_sec, 0, "{bad}");
        }
        assert_eq!(valid_heartbeat_interval_sec(30), Some(30));
        assert_eq!(valid_heartbeat_interval_sec(3600), Some(3600));
        // Entry visibility + profile: explicit false hides,
        // missing fields/worker keep everything shown (None =
        // keep the persisted verdict).
        let entries = parse_license_status(&serde_json::json!({
            "ok": true,
            "entry_visibility": {"show_register": false,
                                 "show_activation": false},
            "account": {"username": "池小池_01", "avatar_hash": "beef"},
        }));
        let visibility = entries.entry_visibility.expect("visibility parsed");
        assert!(visibility.show_login);
        assert!(!visibility.show_register && !visibility.show_activation);
        assert_eq!(entries.account_username, "池小池_01");
        assert_eq!(entries.account_avatar_hash.as_deref(), Some("beef"));
        assert!(clean.account_avatar_hash.is_none());
        assert!(clean.entry_visibility.is_none());
        assert!(clean.account_username.is_empty());
        assert!(EntryVisibility::default().is_default());
        let partial: EntryVisibility =
            serde_json::from_value(serde_json::json!({"show_login": false})).unwrap();
        assert!(!partial.show_login && partial.show_register && partial.show_activation);
    }

    #[test]
    fn license_status_parses_entitlements_and_old_worker_keeps_snapshot() {
        let status = parse_license_status(&serde_json::json!({
            "ok": true,
            "trial_until_ms": 1_700_086_400_000u64,
            "trial_days_left": 1,
            "paid": false,
            "support": {"qq": " 12345 ", "wechat": "eirvan-help",
                        "email": "help@example.com",
                        "url": "https://example.com/support"},
            "feature_overrides": {"history": false, "preview": true,
                                  "not_a_feature": false, "guide": "yes"},
        }));
        assert!(status.entitlements_present);
        assert_eq!(status.trial_until_ms, Some(1_700_086_400_000));
        assert_eq!(status.trial_days_left, Some(1));
        assert!(!status.paid);
        assert_eq!(status.support.qq, "12345");
        assert_eq!(status.support.wechat, "eirvan-help");
        assert_eq!(status.support.url, "https://example.com/support");
        // Unknown ids and non-boolean values never become switches.
        assert_eq!(status.feature_overrides.len(), 2);
        assert_eq!(status.feature_overrides.get("history"), Some(&false));
        assert_eq!(status.feature_overrides.get("preview"), Some(&true));
        // A dangerous support url is dropped, other fields stay.
        let bad_url = parse_license_status(&serde_json::json!({
            "support": {"qq": "1", "url": "javascript:alert(1)"}
        }));
        assert_eq!(bad_url.support.qq, "1");
        assert!(bad_url.support.url.is_empty());
        // Old worker: no entitlement fields at all, so the host
        // keeps its persisted snapshot instead of wiping it.
        let old = parse_license_status(&serde_json::json!({"ok": true}));
        assert!(!old.entitlements_present);
        assert!(old.trial_until_ms.is_none() && old.support.is_empty());
        // Trial explicitly ended by the new server: fields are
        // present but empty, which does replace the snapshot.
        let ended = parse_license_status(&serde_json::json!({
            "trial_until_ms": null, "trial_days_left": 0, "paid": true,
            "support": {}, "feature_overrides": {}
        }));
        assert!(ended.entitlements_present && ended.paid);
        assert!(ended.trial_until_ms.is_none());
        assert_eq!(ended.trial_days_left, Some(0));
    }

    #[test]
    fn trial_and_feature_override_semantics() {
        let day = 24 * 60 * 60 * 1000;
        let now = 1_700_000_000_000;
        assert!(trial_active(Some(now + day), None, now));
        assert!(!trial_active(Some(now), Some(5), now)); // timestamp wins
        assert!(trial_active(None, Some(3), now));
        assert!(!trial_active(None, Some(0), now));
        assert!(!trial_active(None, None, now));
        // Display rounds the last partial day up, 0 once expired,
        // None when the server never reported a trial.
        assert_eq!(
            trial_days_left_display(Some(now + day + 1), None, now),
            Some(2)
        );
        assert_eq!(trial_days_left_display(Some(now + 1), None, now), Some(1));
        assert_eq!(trial_days_left_display(Some(now), None, now), Some(0));
        assert_eq!(trial_days_left_display(None, Some(4), now), Some(4));
        assert_eq!(trial_days_left_display(None, Some(-2), now), Some(0));
        assert_eq!(trial_days_left_display(None, None, now), None);
        // Server false kills; server true never overrides a
        // manifest/local off (master switch wins).
        assert!(feature_override_allows(true, None));
        assert!(feature_override_allows(true, Some(true)));
        assert!(!feature_override_allows(true, Some(false)));
        assert!(!feature_override_allows(false, Some(true)));
        assert!(!feature_override_allows(false, None));
        // A/B: no experiment = manifest verdict; B walks the new
        // behaviour even while the manifest has it off; A is the
        // control (off); a server kill beats B.
        assert!(experiment_allows(true, None, None));
        assert!(!experiment_allows(false, None, None));
        assert!(experiment_allows(false, None, Some(true)));
        assert!(!experiment_allows(true, None, Some(false)));
        assert!(!experiment_allows(true, Some(false), Some(true)));
        // Invite campaign parses only as an object; absent =
        // keep the persisted verdict (old worker).
        let on = parse_license_status(&serde_json::json!({
            "invite": {"enabled": true, "reward_days": 7}
        }));
        assert_eq!(on.invite, Some((true, 7)));
        let off = parse_license_status(&serde_json::json!({
            "invite": {"enabled": false, "reward_days": 7}
        }));
        assert_eq!(off.invite, Some((false, 7)));
        assert_eq!(parse_license_status(&serde_json::json!({})).invite, None);
    }

    #[test]
    fn redeem_answer_parsing() {
        let ok = parse_redeem(&serde_json::json!({
            "ok": true, "granted_until_ms": 123u64, "days": 30
        }))
        .unwrap();
        assert_eq!(
            ok,
            RedeemOutcome {
                granted_until_ms: 123,
                days: 30
            }
        );
        assert_eq!(
            parse_redeem(&serde_json::json!({"ok": false, "error": "兑换码已被使用"})),
            Err("兑换码已被使用".to_owned())
        );
        // No human error from the server: generic human message,
        // never a bare status code / empty string.
        assert!(parse_redeem(&serde_json::json!({"ok": false})).is_err());
        assert!(parse_redeem(&serde_json::json!({})).is_err());
    }

    #[test]
    fn license_time_anchors_to_server_and_catches_rollback() {
        let day = 24 * 60 * 60 * 1000;
        let server = 1_700_000_000_000;
        // Fresh heartbeat: server + monotonic elapsed wins, even if
        // the local clock was rolled back an hour.
        assert_eq!(
            license_time_verdict(server - 3_600_000, server, server, Some(60_000), 0, None),
            Ok(server + 60_000)
        );
        // Offline, consistent clock 3 days later: fine.
        assert_eq!(
            license_time_verdict(server + 3 * day, server, server, None, 0, None),
            Ok(server + 3 * day)
        );
        // Rolled back behind the last heartbeat: anomaly, the
        // license cannot be extended by turning the clock back.
        assert_eq!(
            license_time_verdict(server - day, server, server, None, 0, None),
            Err(LicenseTimeError::ClockAnomaly)
        );
        // Small drift within tolerance is not an anomaly, and
        // effective time still never drops below server time.
        assert_eq!(
            license_time_verdict(server - 60_000, server, server, None, 0, None),
            Ok(server)
        );
        // Offline past the 7-day grace: must verify online again.
        assert_eq!(
            license_time_verdict(server + 7 * day + 1, server, server, None, 0, None),
            Err(LicenseTimeError::GraceExpired)
        );
        assert!(license_time_verdict(server + 7 * day, server, server, None, 0, None).is_ok());
        // Never online: grace runs from first sight of the code.
        assert!(license_time_verdict(server + 6 * day, 0, 0, None, server, None).is_ok());
        assert_eq!(
            license_time_verdict(server + 8 * day, 0, 0, None, server, None),
            Err(LicenseTimeError::GraceExpired)
        );
        assert_eq!(
            license_time_verdict(server - day, 0, 0, None, server, None),
            Err(LicenseTimeError::ClockAnomaly)
        );
        // Short code: grace is capped at the code's own duration
        // (a 1-day code gets 1 day of offline grace, not 7).
        assert!(license_time_verdict(server + day, server, server, None, 0, Some(day)).is_ok());
        assert_eq!(
            license_time_verdict(server + day + 1, server, server, None, 0, Some(day)),
            Err(LicenseTimeError::GraceExpired)
        );
        assert_eq!(
            license_time_verdict(server + 2 * day, 0, 0, None, server, Some(day)),
            Err(LicenseTimeError::GraceExpired)
        );
        // Jumping forward only expires sooner.
        assert_eq!(
            license_time_verdict(server + 30 * day, server, server, None, 0, None),
            Err(LicenseTimeError::GraceExpired)
        );
        // Fresh code first seen long after the last heartbeat:
        // grace runs from first sighting, not from the stale
        // heartbeat, so a 1-hour code entered offline activates
        // instead of being born grace-expired.
        let hour = 3_600_000;
        assert!(
            license_time_verdict(
                server + 30 * day,
                server,
                server,
                None,
                server + 30 * day,
                Some(hour)
            )
            .is_ok()
        );
        // …but that same code an hour later, still offline, is out.
        assert_eq!(
            license_time_verdict(
                server + 30 * day + hour + 1,
                server,
                server,
                None,
                server + 30 * day,
                Some(hour)
            ),
            Err(LicenseTimeError::GraceExpired)
        );
    }

    #[test]
    fn integrity_matches_signed_manifest_and_skips_debug() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("eirvan.exe");
        std::fs::write(&exe, b"genuine build").unwrap();
        let release = |bytes: &[u8]| Release {
            version: Version::new(0, 1, 0),
            notes: String::new(),
            rollout: 100,
            paused: false,
            channel: crate::Channel::Stable,
            artifact: Artifact {
                size: bytes.len() as u64,
                blake3: blake3::hash(bytes).to_hex().to_string(),
                urls: vec![],
            },
            patches: vec![],
        };
        let manifest = Manifest {
            editor: vec![release(b"genuine build")],
            ..Manifest::default()
        };
        assert_eq!(
            verify_integrity(
                &exe,
                &manifest,
                Product::Editor,
                &Version::new(0, 1, 0),
                false
            ),
            IntegrityStatus::Ok
        );
        // Tampered/corrupted exe: matches no signed release.
        std::fs::write(&exe, b"genuine build!").unwrap();
        assert_eq!(
            verify_integrity(
                &exe,
                &manifest,
                Product::Editor,
                &Version::new(0, 1, 0),
                false
            ),
            IntegrityStatus::Mismatch
        );
        // Debug builds are never accused, whatever is on disk.
        assert_eq!(
            verify_integrity(
                &exe,
                &manifest,
                Product::Editor,
                &Version::new(0, 1, 0),
                true
            ),
            IntegrityStatus::Skipped
        );
        // No manifest releases yet / unreadable exe: no verdict,
        // never a false mismatch.
        assert_eq!(
            verify_integrity(
                &exe,
                &Manifest::default(),
                Product::Editor,
                &Version::new(0, 1, 0),
                false
            ),
            IntegrityStatus::Unknown
        );
        assert_eq!(
            verify_integrity(
                &dir.path().join("missing.exe"),
                &manifest,
                Product::Editor,
                &Version::new(0, 1, 0),
                false
            ),
            IntegrityStatus::Unknown
        );
        // A just-installed update (exe on disk is a newer signed
        // release than the running one) still counts as genuine.
        let mut updated = manifest.clone();
        updated.editor.push(release(b"genuine build!"));
        assert_eq!(
            verify_integrity(
                &exe,
                &updated,
                Product::Editor,
                &Version::new(0, 1, 0),
                false
            ),
            IntegrityStatus::Ok
        );
        // Self-compiled release whose version was never signed
        // (manifest only carries 0.1.0): unofficial, not tampering.
        std::fs::write(&exe, b"local release build").unwrap();
        assert_eq!(
            verify_integrity(
                &exe,
                &manifest,
                Product::Editor,
                &Version::new(0, 2, 0),
                false
            ),
            IntegrityStatus::Unofficial
        );
        assert_eq!(IntegrityStatus::Mismatch.as_str(), "mismatch");
        assert_eq!(IntegrityStatus::Unofficial.as_str(), "unofficial");
        assert_eq!(
            windows_tz_to_iana("China Standard Time"),
            Some("Asia/Shanghai")
        );
        assert_eq!(windows_tz_to_iana("Customized Time Zone"), None);
    }

    #[test]
    fn failing_update_is_rolled_back() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("app.exe");
        std::fs::write(&exe, b"v1").unwrap();
        apply_binary(&exe, b"v2").unwrap();
        let version = Version::new(0, 2, 0);
        let client = Client::at(Product::Editor, version.clone(), dir.path().join("state"));
        let mut state = client.state();
        state.pending = Some(Pending {
            version: version.clone(),
            attempts: 0,
        });
        client.save_state(&state).unwrap();
        assert_eq!(client.on_startup(&exe), StartupAction::Continue);
        assert_eq!(client.on_startup(&exe), StartupAction::Continue);
        assert_eq!(client.on_startup(&exe), StartupAction::RestartPrevious);
        assert_eq!(std::fs::read(&exe).unwrap(), b"v1");
        assert_eq!(client.state().blocked, vec![version]);
    }

    #[test]
    fn sequence_rollback_is_refused_and_rotation_persists() {
        let dir = tempfile::tempdir().unwrap();
        let client = Client::at(
            Product::Editor,
            Version::new(0, 1, 0),
            dir.path().join("state"),
        );
        let verified = |sequence, rotated_to| VerifiedManifest {
            manifest: Manifest {
                sequence,
                ..Manifest::default()
            },
            rotated_to,
        };
        let new_key = "ab".repeat(32);
        assert!(
            client
                .accept(b"{}", verified(5, Some(new_key.clone())))
                .unwrap()
                .is_some()
        );
        assert_eq!(client.state().last_sequence, 5);
        assert_eq!(
            client.state().rotated_public_key.as_deref(),
            Some(new_key.as_str())
        );
        // An older publication cannot roll the sequence or the key back.
        assert!(
            client
                .accept(b"{}", verified(4, Some("cd".repeat(32))))
                .unwrap()
                .is_none()
        );
        assert_eq!(client.state().last_sequence, 5);
        assert_eq!(
            client.state().rotated_public_key.as_deref(),
            Some(new_key.as_str())
        );
    }

    #[test]
    fn heartbeat_batch3_fields_parse_and_old_worker_defaults() {
        let status = parse_license_status(&serde_json::json!({
            "ok": true, "server_time_ms": 5,
            "experiments": [{"id":"e1","feature":"preview","variant":"b","bucket":3,"percent":50}],
            "renewal": {"remind_days": 5, "purchase_url": "https://example.com/buy"},
            "grant_expires_ms": 999, "grant_tier": "pro",
            "blacklist_hash": "abc",
            "blacklist": [{"device_code_hash":"abc123","until_ms":null}],
            "tickets": [{"id":7,"status":"doing","reply":"在修"}]
        }));
        assert_eq!(status.experiments.as_ref().unwrap()[0].variant, "b");
        assert_eq!(
            status.renewal,
            Some((5, "https://example.com/buy".to_owned()))
        );
        assert_eq!(status.grant_expires_ms, 999);
        assert_eq!(
            status.blacklist.as_ref().unwrap()[0].device_code_hash,
            "abc123"
        );
        assert!(status.blacklist.as_ref().unwrap()[0].device_code.is_empty());
        assert_eq!(status.tickets.as_ref().unwrap()[0].status, "doing");
        // Old worker: fields absent = keep the local copy, which
        // is exactly what `None` (not an empty replacement) says.
        let old = parse_license_status(&serde_json::json!({"ok": true}));
        assert!(old.experiments.is_none() && old.blacklist.is_none());
        assert!(old.renewal.is_none() && old.tickets.is_none());
        assert_eq!(old.grant_expires_ms, 0);
        // Present-but-empty clears: the server turned renewal
        // reminders / experiments / tickets off and the client
        // must drop its persisted copies instead of keeping them.
        let cleared = parse_license_status(&serde_json::json!({
            "ok": true, "server_time_ms": 5,
            "experiments": [], "renewal": {"remind_days": 0, "purchase_url": ""},
            "tickets": []
        }));
        assert_eq!(cleared.experiments, Some(Vec::new()));
        assert_eq!(cleared.renewal, Some((0, String::new())));
        assert_eq!(cleared.tickets, Some(Vec::new()));
        let nulled = parse_license_status(&serde_json::json!({
            "experiments": null, "renewal": null, "tickets": null
        }));
        assert_eq!(nulled.experiments, Some(Vec::new()));
        assert_eq!(nulled.renewal, Some((0, String::new())));
        assert_eq!(nulled.tickets, Some(Vec::new()));
        // Non-https purchase links never reach the UI.
        let bad = parse_license_status(&serde_json::json!({
            "renewal": {"remind_days": 999, "purchase_url": "http://evil.example"}
        }));
        assert_eq!(bad.renewal, Some((0, String::new())));
    }

    #[test]
    fn heartbeat_answer_must_confirm_ok_and_server_time() {
        assert!(heartbeat_response_valid(
            &serde_json::json!({"ok": true, "server_time_ms": 5})
        ));
        // Error bodies, missing/false ok, missing/zero server
        // time: none of these may be applied as a verdict.
        for bad in [
            serde_json::json!({"error": "nope", "server_time_ms": 5}),
            serde_json::json!({"ok": false, "server_time_ms": 5}),
            serde_json::json!({"ok": true}),
            serde_json::json!({"ok": true, "server_time_ms": 0}),
            serde_json::json!({"banned": false}),
        ] {
            assert!(!heartbeat_response_valid(&bad), "{bad}");
        }
    }

    #[test]
    fn paid_flag_is_bounded_by_its_expiry() {
        let now = 1_000_000;
        // No expiry fields: the flag stands alone.
        assert!(paid_active(true, None, None, now));
        assert!(!paid_active(false, None, None, now));
        // Expiry in the future: still paid; expiry passed while
        // offline: the stale flag no longer unlocks.
        assert!(paid_active(true, Some(now + 1), None, now));
        assert!(!paid_active(true, Some(now), Some(5), now));
        assert!(!paid_active(true, None, Some(0), now));
        assert!(paid_active(true, None, Some(2), now));
    }

    #[test]
    fn proxy_server_formats() {
        assert_eq!(
            proxy_server_to_url("127.0.0.1:7890").as_deref(),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(
            proxy_server_to_url("http=127.0.0.1:7890;https=127.0.0.1:7891").as_deref(),
            Some("http://127.0.0.1:7891")
        );
        assert_eq!(
            proxy_server_to_url("socks=127.0.0.1:7891").as_deref(),
            Some("socks5://127.0.0.1:7891")
        );
        assert_eq!(proxy_server_to_url("  "), None);
    }

    #[test]
    fn global_activation_parse_union_and_offline_grace() {
        // Explicit on/off from the heartbeat.
        let on = parse_license_status(&serde_json::json!({
            "global_activation": {"enabled": true, "updated_ms": 42}
        }));
        assert_eq!(on.global_activation, Some((true, 42)));
        let off = parse_license_status(&serde_json::json!({
            "global_activation": {"enabled": false, "updated_ms": 43}
        }));
        assert_eq!(off.global_activation, Some((false, 43)));
        // Old worker sends nothing: keep the persisted verdict.
        let old = parse_license_status(&serde_json::json!({"ok": true}));
        assert_eq!(old.global_activation, None);
        // Present but malformed reads as off, never on.
        for bad in [
            serde_json::json!({"global_activation": {"enabled": "yes"}}),
            serde_json::json!({"global_activation": {}}),
            serde_json::json!({"global_activation": true}),
            serde_json::json!({"global_activation": null}),
        ] {
            assert_eq!(
                parse_license_status(&bad).global_activation,
                Some((false, 0)),
                "{bad}"
            );
        }
        // Union: the switch alone unlocks, and switching it off
        // restores exactly the other sources' verdict (code /
        // account / trial-paid / grant each stand on their own).
        assert!(entitlement_union(false, false, false, false, true));
        assert!(!entitlement_union(false, false, false, false, false));
        for source in 0..4 {
            let mut flags = [false; 5];
            flags[source] = true;
            assert!(
                entitlement_union(flags[0], flags[1], flags[2], flags[3], false),
                "source {source} survives switch-off"
            );
        }
        // Offline cache: cached on + within grace unlocks;
        // grace expired or clock rolled back pauses until the
        // next heartbeat re-confirms.
        assert!(global_activation_active(true, &Ok(1_000)));
        assert!(!global_activation_active(
            true,
            &Err(LicenseTimeError::GraceExpired)
        ));
        assert!(!global_activation_active(
            true,
            &Err(LicenseTimeError::ClockAnomaly)
        ));
        assert!(!global_activation_active(false, &Ok(1_000)));
        // The grace verdict itself: 6 days after the last
        // heartbeat still ok, 8 days is past the 7-day grace.
        let day = 24 * 60 * 60 * 1000;
        let server = 1_700_000_000_000;
        assert!(license_time_verdict(server + 6 * day, server, server, None, 0, None).is_ok());
        assert_eq!(
            license_time_verdict(server + 8 * day, server, server, None, 0, None),
            Err(LicenseTimeError::GraceExpired)
        );
    }

    #[test]
    fn heartbeat_merge_keeps_local_only_announcements() {
        let local = vec![
            ServerAnnouncement {
                id: 9,
                title: "分群".into(),
                local_only: true,
                ..Default::default()
            },
            ServerAnnouncement {
                id: 3,
                title: "旧公告".into(),
                created_ms: 100,
                ..Default::default()
            },
            // Legacy push entry: no local_only flag, created_ms 0.
            ServerAnnouncement {
                id: 8,
                title: "旧推送".into(),
                ..Default::default()
            },
        ];
        let heartbeat = vec![ServerAnnouncement {
            id: 4,
            title: "新公告".into(),
            created_ms: 200,
            ..Default::default()
        }];
        let merged = merge_server_announcements(&local, heartbeat);
        let ids: Vec<u64> = merged.iter().map(|a| a.id).collect();
        // Heartbeat list wins for server announcements (id 3 is
        // gone), local-only pushes (9, 8) survive.
        assert_eq!(ids, vec![4, 9, 8]);
        // Same id in the heartbeat replaces the local-only copy.
        let replaced = merge_server_announcements(
            &local,
            vec![ServerAnnouncement {
                id: 9,
                title: "服务端版".into(),
                created_ms: 300,
                ..Default::default()
            }],
        );
        assert_eq!(replaced[0].title, "服务端版");
        assert_eq!(replaced.iter().filter(|a| a.id == 9).count(), 1);
    }

    #[test]
    fn invite_claim_parses_reward_and_error() {
        let ok = parse_invite_claim(&serde_json::json!({
            "ok": true, "status": "rewarded", "rewarded": true,
            "reward_days": 7, "server_time_ms": 5
        }))
        .unwrap();
        assert_eq!(ok.status, "rewarded");
        assert!(ok.rewarded && ok.reward_days == 7);
        let already = parse_invite_claim(&serde_json::json!({
            "ok": true, "status": "already_claimed", "rewarded": false,
            "reward_days": 7
        }))
        .unwrap();
        assert_eq!(already.status, "already_claimed");
        assert_eq!(
            parse_invite_claim(&serde_json::json!({"error": "邀请活动还没开启"})),
            Err("邀请活动还没开启".to_owned())
        );
        assert!(parse_invite_claim(&serde_json::json!({})).is_err());
    }

    #[test]
    fn blacklist_matches_by_hash_and_by_signed_export_code() {
        // Server contract vector:
        // sha256("eirvan-blacklist:E-AAAA-BBBB-CCCC-DDDD").
        assert_eq!(
            blacklist_device_hash("E-AAAA-BBBB-CCCC-DDDD"),
            "12483a074dbef93a6a8baf0458fdf86364798d5cd96dd0ee400d4bc49a440d7a"
        );
        // Case/whitespace in the local code does not change it.
        assert_eq!(
            blacklist_device_hash(" e-aaaa-bbbb-cccc-dddd "),
            blacklist_device_hash("E-AAAA-BBBB-CCCC-DDDD")
        );
        let heartbeat_entries = vec![BlacklistShareEntry {
            device_code_hash: blacklist_device_hash("E-AAAA-BBBB-CCCC-DDDD"),
            until_ms: Some(2_000),
            ..Default::default()
        }];
        // Hash entry bans this device until its expiry, and no
        // other device.
        assert!(blacklist_ban(&heartbeat_entries, "E-AAAA-BBBB-CCCC-DDDD", 1_999).is_some());
        assert!(blacklist_ban(&heartbeat_entries, "E-AAAA-BBBB-CCCC-DDDD", 2_000).is_none());
        assert!(blacklist_ban(&heartbeat_entries, "E-XXXX-YYYY-ZZZZ-WWWW", 1_000).is_none());
        // Signed-export entries still match by plaintext code
        // and keep their note.
        let export_entries = vec![BlacklistShareEntry {
            device_code: "E-AAAA-BBBB-CCCC-DDDD".into(),
            note: "abuse".into(),
            ..Default::default()
        }];
        let ban = blacklist_ban(&export_entries, "e-aaaa-bbbb-cccc-dddd", 1_000).unwrap();
        assert_eq!(ban.note, "abuse");
        assert!(ban.until_ms.is_none());
        // An entry with neither code nor hash matches nothing.
        assert!(
            blacklist_ban(
                &[BlacklistShareEntry::default()],
                "E-AAAA-BBBB-CCCC-DDDD",
                0
            )
            .is_none()
        );
    }

    #[test]
    fn blacklist_export_signature_verifies_and_tamper_fails() {
        use ed25519_dalek::{Signer as _, SigningKey};
        let signing = SigningKey::from_bytes(&[7u8; 32]);
        let payload = serde_json::json!({
            "kind": "eirvan-blacklist", "version": 1, "issued_ms": 1,
            "hash": "h1",
            "entries": [{"device_code":"E-BAD1","note":"abuse","created_ms":1,"until_ms":null}]
        })
        .to_string();
        let signature = signing.sign(payload.as_bytes());
        let b64 = |bytes: &[u8]| {
            const TABLE: &[u8] =
                b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let mut out = String::new();
            for chunk in bytes.chunks(3) {
                let n = chunk.iter().fold(0u32, |a, b| (a << 8) | u32::from(*b))
                    << (8 * (3 - chunk.len()));
                for i in 0..4 {
                    out.push(if i <= chunk.len() {
                        TABLE[((n >> (18 - 6 * i)) & 63) as usize] as char
                    } else {
                        '='
                    });
                }
            }
            out
        };
        let export = serde_json::json!({
            "kind": "eirvan-blacklist",
            "signed_payload": payload,
            "public_key": b64(signing.verifying_key().as_bytes()),
            "signature": b64(&signature.to_bytes()),
        })
        .to_string();
        let (entries, key, hash) = verify_blacklist_export(&export).unwrap();
        assert_eq!(entries[0].device_code, "E-BAD1");
        assert!(!key.is_empty() && hash == "h1");
        let tampered = export.replace("E-BAD1", "E-GOOD");
        assert!(verify_blacklist_export(&tampered).is_err());
    }
}
