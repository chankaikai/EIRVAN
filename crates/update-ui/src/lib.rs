//! The update banner and announcement list, shared by both desktop programs.

mod startup;

use eirvan_i18n::{t, tf};
use eirvan_settings::AnimationMode;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use eirvan_update::{
    AccountInfo, Activation, Announcement, AuthOutcome, BanInfo, BlacklistShareEntry, Client,
    CrashReport, EntryVisibility, Faq, Feedback, FeedbackReply, HEARTBEAT_INTERVAL_DEFAULT_SEC,
    Heartbeat, IntegrityStatus, Level, LicenseTimeError, Manifest, Product, PushEvent, Release,
    ServerAnnouncement, SupportInfo, TicketInfo, account_me, blacklist_ban, entitlement_union,
    experiment_allows, global_activation_active, license_time_verdict, local_timezone,
    local_tz_offset_min, merge_server_announcements, os_description, paid_active, post_crash,
    post_feedback, post_feedback_outcome, post_feedback_reply_read, post_heartbeat_as, post_report,
    run_push_loop, trial_active, trial_days_left_display, valid_heartbeat_interval_sec,
    valid_link_url, verify_activation_code, verify_blacklist_export, verify_integrity,
};
use gpui::{
    Animation, AnimationExt as _, AnyElement, App, AppContext as _, Context, EventEmitter, Hsla,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Icon, Sizable as _, button::Button, h_flex, text::TextView, v_flex,
};
use gpui_kit_assets::IconName;

pub use startup::handle_startup;

/// How often switches and announcements are re-read while running.
const INTERVAL: Duration = Duration::from_secs(10 * 60);
// License heartbeat cadence is publisher-configured server-side
// (admin app, 30s..60min, default 5 minutes): every heartbeat
// answer carries it and the loop below retimes without restart.
// The backend's online window follows the interval.

/// The host should save, then call [`UpdateCenter::restart`].
pub struct RestartRequested;

enum Phase {
    Idle,
    Available(Box<Release>),
    /// Downloading/installing in the background; the counters are
    /// written by the download thread (bytes fetched / artifact
    /// size) and read by the host's progress bar.
    Downloading {
        downloaded: Arc<AtomicU64>,
        total: Arc<AtomicU64>,
    },
    Ready,
}

/// Read-only snapshot of the update state, for hosts that present the
/// check-for-updates entry inside their own settings UI instead of
/// rendering this crate's bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdatePhase {
    Idle,
    Available { version: String, notes: String },
    Downloading { downloaded: u64, total: u64 },
    Ready,
}

type ActivationCacheEntry = (String, Result<Activation, String>, u64);

pub struct UpdateCenter {
    client: Client,
    /// Resolved at startup: after an update the running file is renamed.
    exe: PathBuf,
    manifest: Manifest,
    phase: Phase,
    status: SharedString,
    open: bool,
    /// Announcement panel motion state. Entrance and exit are a
    /// pair on the same path (from / back to the bell, top-right):
    /// opening slides down out of the bell, closing slides back up
    /// into it, faster. `panel_closing` keeps the panel rendered
    /// during the exit; the cleanup `set_open(false)` used to do
    /// instantly (just-read list, detail selection) is deferred to
    /// the exit's end so content never jumps mid-animation.
    /// `panel_from`/`panel_to` are visibility fractions (0 hidden,
    /// 1 settled) so interrupting mid-flight — bell clicked during
    /// the exit, × during the entrance — retargets from the
    /// current pose instead of restarting or queueing.
    panel_closing: bool,
    panel_gen: u64,
    panel_from: f32,
    panel_to: f32,
    panel_started: Option<std::time::Instant>,
    panel_duration_ms: u64,
    /// Detail slide: generation + direction (+1 into a detail,
    /// content arrives from the right; -1 back to the list, from
    /// the left), so forward/back are mirror images.
    detail_gen: u64,
    detail_dir: f32,
    /// Host's effective animation mode (settings + accessibility +
    /// remote `animations` switch), forwarded on toggle; auto-open
    /// (push/important) uses the last forwarded value.
    animation_mode: AnimationMode,
    /// Loaded once: these are asked for on every frame.
    install_id: String,
    read: Vec<u64>,
    /// History announcements deleted locally (persisted); filtered
    /// out of both sections. Only read ids ever land here.
    deleted: Vec<u64>,
    /// Ids that were unread when the panel was opened (or opened in
    /// detail while it was open). They are already marked read and
    /// the badge is cleared, but stay in the unread section for this
    /// viewing so the user can see what is new; on the next open
    /// they are history.
    just_read: Vec<u64>,
    /// Announcement whose detail is showing instead of the list.
    selected: Option<u64>,
    /// This machine's device code, for targeted rules/announcements,
    /// beta channel, blacklist and (only when enabled) reporting.
    device_code: String,
    /// User's reporting switch (settings, default off). The host
    /// sets it at startup and whenever the toggle changes.
    report_enabled: bool,
    /// Host-forwarded settings endpoint; None = use manifest,
    /// Some("") = server traffic disabled by the user.
    endpoint_override: Option<String>,
    /// Effective device ban (server heartbeat, signed-manifest
    /// blacklist, or the persisted last verdict while offline).
    /// While set and unexpired the host shows the banned screen and
    /// refuses entry; saving/closing/settings stay open.
    ban: Option<BanInfo>,
    /// Activation code forwarded by the host (settings), so the
    /// heartbeat can carry its license id for revocation checks.
    activation_code: String,
    /// License id the backend reported revoked (persisted).
    revoked_license_id: String,
    /// Cached activation verdict: (code, result, checked_ms). The
    /// dispatch layer asks on every command; Ed25519 verification
    /// per keystroke-command would be wasteful. Re-verified when
    /// the code changes or a minute passes (expiry/revocation).
    activation_cache: std::cell::RefCell<Option<ActivationCacheEntry>>,
    /// Server-time anchor from the last successful heartbeat this
    /// session: (server_time_ms, monotonic instant it arrived).
    /// While fresh, activation expiry uses server time plus
    /// monotonic elapsed, ignoring the local wall clock entirely.
    server_anchor: Option<(u64, std::time::Instant)>,
    /// Persisted anchors (see `State`): last server time, local
    /// reading then, and the never-online grace anchor.
    last_server_time_ms: u64,
    last_heartbeat_local_ms: u64,
    grace_code_hash: String,
    grace_start_ms: u64,
    renewed_license_id: String,
    renewed_until_ms: u64,
    /// License identities already consumed on this machine; a
    /// consumed timed code never stacks duration again (see
    /// `State::consumed_license_ids`).
    consumed_license_ids: Vec<String>,
    /// When the account entitlement was last confirmed online;
    /// anchors its offline grace (permanent included).
    account_entitlement_anchor_ms: u64,
    /// Current heartbeat cadence in seconds: last value the
    /// server sent (persisted in State), else the 5-minute
    /// default. Updated by every successful heartbeat.
    heartbeat_interval_sec: u64,
    /// Server endpoint shared with the realtime push thread;
    /// updated whenever settings or the manifest retarget it
    /// (`None` = push channel off, heartbeat only).
    push_endpoint: Arc<std::sync::RwLock<Option<String>>>,
    /// Region service policy verdict (publisher message while
    /// this device's IP region is outside the service area,
    /// empty = allowed). Persisted like the ban; while set the
    /// host shows the 「该地区暂未开放」screen.
    region_block_message: String,
    /// Server announcements (backend 公告) + read ids + publisher
    /// feedback replies; persisted in State.
    server_announcements: Vec<ServerAnnouncement>,
    read_server_announcements: Vec<u64>,
    feedback_replies: Vec<FeedbackReply>,
    /// Unread reply ids this session (badge/status until viewed).
    unread_reply_ids: Vec<u64>,
    /// Forced-upgrade verdict (min-version) + gray-release gate.
    force_update_message: String,
    min_version: String,
    update_rollout_percent: u64,
    update_rollout_hit: bool,
    /// Self-integrity verdict against the signed manifest,
    /// computed in the background at startup (and after each
    /// manifest refresh) and reported with every heartbeat.
    /// Mismatch = suspected tampering/corruption: the host
    /// restricts use and asks for an official reinstall.
    integrity: IntegrityStatus,
    /// Logged-in account (empty email = logged out) and its last
    /// confirmed verdict. The heartbeat carries the session
    /// token; account-bound licenses then unlock pro features on
    /// every bound device, and an account ban shows its screen.
    account_email: String,
    account_token: String,
    account_banned: bool,
    account_ban_note: String,
    /// Entitlement expiry from account-bound licenses
    /// (0 = none, u64::MAX = permanent).
    account_entitled_until_ms: u64,
    /// Server maintenance verdict from the heartbeat (persisted
    /// in State; the manifest maintenance is separate, see
    /// `maintenance()`). While enabled the host shows the
    /// maintenance screen.
    server_maintenance_enabled: bool,
    server_maintenance_message: String,
    /// This build was disabled server-side (forced upgrade),
    /// persisted like maintenance.
    version_disabled: bool,
    version_disabled_message: String,
    /// Pending account deletion request time (0 = none).
    account_delete_requested_ms: u64,
    /// FAQ entries the server matched to the last feedback send.
    feedback_suggestions: Vec<Faq>,
    /// Last full account snapshot (devices etc.) for settings.
    account_info: Option<AccountInfo>,
    /// Display profile (username + avatar data URL), persisted
    /// in State; heartbeat username/avatar-hash keep it synced
    /// when the profile changes on another device or the site.
    account_username: String,
    account_avatar: String,
    account_avatar_hash: String,
    /// Guards the background /auth/me refetch after a heartbeat
    /// reports a different avatar hash.
    profile_refreshing: bool,
    /// Entry visibility verdict (login/register/activation
    /// entries), persisted; default all shown.
    entry_visibility: EntryVisibility,
    /// Entitlement snapshot from the last heartbeat that carried
    /// one (persisted in `State`, restored at startup so trial /
    /// paid / support / overrides work offline): trial expiry +
    /// server days-left, server-side paid flag, support contacts
    /// and per-device feature kill-switches.
    trial_until_ms: Option<u64>,
    trial_days_left: Option<i64>,
    paid: bool,
    /// Publisher's one-click activate-everyone switch (last
    /// heartbeat/push verdict, persisted in State). A separate
    /// entitlement layer: unioned in `is_activated`, never
    /// merged into trial/paid, so switching it off restores
    /// the device's own verdict untouched.
    global_activation_enabled: bool,
    global_activation_updated_ms: u64,
    support: SupportInfo,
    feature_overrides: std::collections::BTreeMap<String, bool>,
    /// Anonymous feature-usage counting switch (settings,
    /// default on). Off = nothing is counted or sent.
    usage_stats_enabled: bool,
    pending_usage: std::collections::BTreeMap<String, u64>,
    /// A/B variants by feature id ("a"/"b"), from heartbeat.
    experiment_variants: std::collections::BTreeMap<String, String>,
    /// Invite campaign verdict (heartbeat `invite`); disabled
    /// blocks `invite_friends` at dispatch. Persisted in State.
    invite_disabled: bool,
    invite_reward_days: u64,
    /// Server-side grant expiry (open-API开通), 0 = none.
    grant_expires_ms: u64,
    renewal_remind_days: u64,
    renewal_purchase_url: String,
    renewal_reminded_for_ms: u64,
    /// Own feedback tickets with publisher progress.
    tickets: Vec<TicketInfo>,
    blacklist_entries: Vec<BlacklistShareEntry>,
    blacklist_hash: String,
    blacklist_public_key: String,
    /// Lets the panel element (built from `&self` + `&App`, because
    /// the host renders it) wire click handlers back to this entity
    /// without changing the host-facing `announcement_panel` API.
    weak: WeakEntity<Self>,
}

impl EventEmitter<RestartRequested> for UpdateCenter {}

fn code_hash(code: &str) -> String {
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    code.trim().hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

// ---- Announcement motion + colour tokens ----
//
// Durations mirror the app's design tokens (apps/eirvan
// editor_view/design.rs): panel 220ms in, exit 160ms (exits are
// faster), detail slide 180ms. Strong ease-out, no overshoot,
// only opacity + offset. Reduced = shorter + fade-mostly; off =
// end state immediately.
const PANEL_ENTER_MS: u64 = 380;
const PANEL_EXIT_MS: u64 = 240;
const DETAIL_SLIDE_MS: u64 = 240;

fn ease_out_strong(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    1. - (1. - t).powf(2.4)
}

fn scaled_ms(designed_ms: u64, mode: AnimationMode) -> u64 {
    ((designed_ms as f32 * mode.duration_scale()) as u64).max(1)
}

/// Visibility fraction along an entrance/exit at raw progress `t`.
fn panel_visibility(from: f32, to: f32, t: f32) -> f32 {
    from + (to - from) * ease_out_strong(t)
}

/// Pose for a visibility fraction: (vertical offset px, opacity).
/// Hidden = 10px up, toward the bell the panel hangs from, so the
/// entrance comes out of the bell and the exit returns into it —
/// same path, opposite directions.
fn panel_pose(visibility: f32, mode: AnimationMode) -> (f32, f32) {
    let v = visibility.clamp(0., 1.);
    let travel = match mode {
        AnimationMode::Full => 40.,
        AnimationMode::Reduced => 8.,
        AnimationMode::Off => 0.,
    };
    (
        -(1. - v) * travel,
        if mode == AnimationMode::Off { 1. } else { v },
    )
}

/// Where an in-flight entrance/exit currently sits, for
/// interrupt-and-retarget: the new leg starts from this fraction.
fn current_visibility(
    from: f32,
    to: f32,
    started: Option<std::time::Instant>,
    duration_ms: u64,
) -> f32 {
    let Some(started) = started else {
        return to;
    };
    if duration_ms <= 1 {
        return to;
    }
    let t = started.elapsed().as_millis() as f32 / duration_ms as f32;
    panel_visibility(from, to, t.min(1.))
}

/// One announcement category's colour language: a solid icon chip
/// (tinted tile + coloured glyph), a category pill and a tinted
/// card — mainstream-app colourful, zero gradients, every colour a
/// theme token so all themes restyle it. Alphas mirror design.rs
/// announcement tokens.
struct CategoryStyle {
    color: Hsla,
    icon: IconName,
}

fn category_chip(style: &CategoryStyle) -> impl IntoElement {
    div()
        .flex_none()
        .size(px(30.))
        .rounded(px(9.))
        .bg(style.color.opacity(0.16))
        .flex()
        .items_center()
        .justify_center()
        .child(Icon::new(style.icon).small().text_color(style.color))
}

fn category_pill(label: impl Into<SharedString>, color: Hsla) -> impl IntoElement {
    div()
        .flex_none()
        .px_1p5()
        .py_0p5()
        .rounded_full()
        .bg(color.opacity(0.14))
        .text_xs()
        .text_color(color)
        .child(label.into())
}

/// Section header: coloured dot + label + count pill in the
/// category colour, so the five sections read as five colours at
/// a glance.
fn section_header(label: &'static str, count: usize, color: Hsla, cx: &App) -> impl IntoElement {
    h_flex()
        .px_1()
        .pt_1p5()
        .items_center()
        .gap_1p5()
        .child(div().flex_none().size(px(7.)).rounded_full().bg(color))
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(category_pill(count.to_string(), color))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

impl UpdateCenter {
    pub fn new(client: Client, exe: PathBuf, cx: &mut Context<Self>) -> Self {
        let status = if Client::configured() {
            ""
        } else {
            t("在线功能未启用：尚未配置签名公钥")
        };
        let state = client.state();
        let manifest = client.cached().unwrap_or_default();
        // Ban at startup, before any network: persisted server
        // verdict or the signed manifest blacklist, whichever is
        // currently in force.
        // Heartbeat entries match by device-code hash, signed
        // exports by plaintext code (see blacklist_ban).
        let shared_ban = blacklist_ban(
            &state.blacklist_entries,
            eirvan_settings::device::device_code(),
            now_ms(),
        );
        let ban = state
            .ban
            .clone()
            .filter(|ban| ban.is_active(now_ms()))
            .or(shared_ban)
            .or_else(|| {
                manifest
                    .active_ban(eirvan_settings::device::device_code(), now_ms())
                    .map(|entry| BanInfo {
                        note: entry.note.clone(),
                        until_ms: entry.until_ms,
                    })
            });
        let mut this = Self {
            install_id: state.install_id,
            read: state.read_announcements,
            deleted: state.deleted_announcements,
            just_read: Vec::new(),
            selected: None,
            device_code: eirvan_settings::device::device_code().to_owned(),
            report_enabled: false,
            endpoint_override: None,
            ban,
            activation_code: String::new(),
            revoked_license_id: state.revoked_license_id,
            activation_cache: std::cell::RefCell::new(None),
            server_anchor: None,
            last_server_time_ms: state.last_server_time_ms,
            last_heartbeat_local_ms: state.last_heartbeat_local_ms,
            grace_code_hash: state.grace_code_hash,
            grace_start_ms: state.grace_start_ms,
            renewed_license_id: state.renewed_license_id,
            renewed_until_ms: state.renewed_until_ms,
            consumed_license_ids: state.consumed_license_ids.clone(),
            // Migration: an entitlement persisted before anchors
            // existed gets one grace window from this start
            // instead of locking instantly; it is persisted by
            // the next state save and never refreshed offline.
            account_entitlement_anchor_ms: if state.account_entitlement_anchor_ms == 0
                && state.account_entitled_until_ms > 0
                && state.last_server_time_ms == 0
            {
                now_ms()
            } else {
                state.account_entitlement_anchor_ms
            },
            heartbeat_interval_sec: valid_heartbeat_interval_sec(state.heartbeat_interval_sec)
                .unwrap_or(HEARTBEAT_INTERVAL_DEFAULT_SEC),
            push_endpoint: Arc::new(std::sync::RwLock::new(None)),
            account_email: state.account_email,
            account_token: state.account_token,
            account_banned: state.account_banned,
            account_ban_note: state.account_ban_note,
            account_entitled_until_ms: state.account_entitled_until_ms,
            server_maintenance_enabled: state.maintenance_enabled,
            server_maintenance_message: state.maintenance_message,
            version_disabled: state.version_disabled,
            version_disabled_message: state.version_disabled_message,
            account_delete_requested_ms: state.account_delete_requested_ms,
            feedback_suggestions: Vec::new(),
            account_info: None,
            account_username: state.account_username.clone(),
            account_avatar: state.account_avatar.clone(),
            account_avatar_hash: String::new(),
            profile_refreshing: false,
            entry_visibility: state.entry_visibility,
            region_block_message: state.region_block_message.clone(),
            server_announcements: state.server_announcements.clone(),
            read_server_announcements: state.read_server_announcements.clone(),
            feedback_replies: state.feedback_replies.clone(),
            unread_reply_ids: Vec::new(),
            force_update_message: state.force_update_message.clone(),
            min_version: state.min_version.clone(),
            update_rollout_percent: if state.update_rollout_percent == 0 {
                100
            } else {
                state.update_rollout_percent
            },
            update_rollout_hit: state.update_rollout_hit,
            integrity: IntegrityStatus::Unknown,
            trial_until_ms: state.trial_until_ms,
            trial_days_left: state.trial_days_left,
            paid: state.paid,
            global_activation_enabled: state.global_activation_enabled,
            global_activation_updated_ms: state.global_activation_updated_ms,
            support: state.support,
            feature_overrides: state.feature_overrides,
            usage_stats_enabled: true,
            pending_usage: state.pending_usage,
            experiment_variants: state.experiment_variants,
            invite_disabled: state.invite_disabled,
            invite_reward_days: state.invite_reward_days,
            grant_expires_ms: state.grant_expires_ms,
            renewal_remind_days: state.renewal_remind_days,
            renewal_purchase_url: state.renewal_purchase_url,
            renewal_reminded_for_ms: state.renewal_reminded_for_ms,
            tickets: Vec::new(),
            blacklist_entries: state.blacklist_entries,
            blacklist_hash: state.blacklist_hash,
            blacklist_public_key: state.blacklist_public_key,
            weak: cx.weak_entity(),
            manifest,
            client,
            exe,
            phase: Phase::Idle,
            status: status.into(),
            open: false,
            panel_closing: false,
            panel_gen: 0,
            panel_from: 0.,
            panel_to: 0.,
            panel_started: None,
            panel_duration_ms: 1,
            detail_gen: 0,
            detail_dir: 1.,
            animation_mode: AnimationMode::Full,
        };
        this.offer();
        if this.status.is_empty() {
            this.status = this.restriction_status();
        }
        if Client::configured() {
            cx.spawn(async move |this, cx| {
                loop {
                    if this.update(cx, |this, cx| this.check(cx)).is_err() {
                        break;
                    }
                    let interval = this
                        .read_with(cx, |this, _| this.check_interval())
                        .unwrap_or(INTERVAL);
                    cx.background_executor().timer(interval).await;
                }
            })
            .detach();
        }
        // License heartbeat (editor only — the admin app must stay
        // usable on a banned machine so the ban can be lifted).
        // This is authorization traffic: it runs regardless of the
        // optional reporting switch, which only gates /report.
        if this.client.product() == Product::Editor {
            cx.spawn(async move |this, cx| {
                loop {
                    if this.update(cx, |this, cx| this.heartbeat(cx)).is_err() {
                        break;
                    }
                    // Wait out the current cadence in short slices
                    // so a shorter interval arriving with the
                    // heartbeat answer takes effect on this very
                    // wait, not one cycle later.
                    let started = std::time::Instant::now();
                    loop {
                        let interval = this
                            .read_with(cx, |this, _| {
                                Duration::from_secs(this.heartbeat_interval_sec)
                            })
                            .unwrap_or(Duration::from_secs(HEARTBEAT_INTERVAL_DEFAULT_SEC));
                        let elapsed = started.elapsed();
                        if elapsed >= interval {
                            break;
                        }
                        let slice = (interval - elapsed).min(Duration::from_secs(5));
                        cx.background_executor().timer(slice).await;
                    }
                }
            })
            .detach();
            // Realtime push channel (editor only, like the
            // heartbeat): ban/unban/revoke/interval/update
            // notices arrive within a second, so the heartbeat
            // interval can stretch without slowing enforcement.
            // The heartbeat remains the fallback and resyncs on
            // every reconnect (PushEvent::Connected).
            this.sync_push_endpoint();
            let (events_tx, events_rx) = std::sync::mpsc::channel::<PushEvent>();
            let push_endpoint = this.push_endpoint.clone();
            let device_code = this.device_code.clone();
            std::thread::Builder::new()
                .name("eirvan-push".into())
                .spawn(move || run_push_loop(push_endpoint, device_code, events_tx))
                .ok();
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(500))
                        .await;
                    let mut batch = Vec::new();
                    while let Ok(event) = events_rx.try_recv() {
                        batch.push(event);
                    }
                    if batch.is_empty() {
                        continue;
                    }
                    let alive = this.update(cx, |this, cx| {
                        for event in batch {
                            this.apply_push_event(event, cx);
                        }
                    });
                    if alive.is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        if this.client.product() == Product::Editor {
            this.check_integrity(cx);
        }
        this
    }

    /// Points the push thread at the current server endpoint
    /// (settings override, manifest, or built-in default).
    fn sync_push_endpoint(&self) {
        if let Ok(mut guard) = self.push_endpoint.write() {
            *guard = self.server_endpoint();
        }
    }

    /// Applies one realtime push. Every verdict is also
    /// persisted exactly like the heartbeat path persists it,
    /// so an offline reopen keeps the same state.
    fn apply_push_event(&mut self, event: PushEvent, cx: &mut Context<Self>) {
        match event {
            PushEvent::Connected => {
                // Resync anything pushed while we were offline.
                self.heartbeat(cx);
            }
            PushEvent::Banned { note, until_ms } => {
                self.ban = Some(BanInfo { note, until_ms });
                self.persist_license_state();
                self.status = self.restriction_status();
                cx.notify();
            }
            PushEvent::Unbanned => {
                self.ban = None;
                self.persist_license_state();
                self.status = self.restriction_status();
                cx.notify();
                // Confirm with the server (also refreshes the
                // server-time anchor after a ban).
                self.heartbeat(cx);
            }
            PushEvent::LicenseRevoked { license_id } => {
                self.revoked_license_id = license_id;
                *self.activation_cache.borrow_mut() = None;
                self.persist_license_state();
                cx.notify();
            }
            PushEvent::LicenseRestored { license_id } => {
                if self.revoked_license_id == license_id {
                    self.revoked_license_id.clear();
                    *self.activation_cache.borrow_mut() = None;
                    self.persist_license_state();
                }
                cx.notify();
            }
            PushEvent::HeartbeatInterval(sec) => {
                self.heartbeat_interval_sec = sec;
                self.persist_license_state();
            }
            PushEvent::UpdateAvailable { message } => {
                self.status = if message.is_empty() {
                    t("有新版本可用，正在检查更新…").into()
                } else {
                    message.into()
                };
                cx.notify();
                self.check(cx);
            }
            PushEvent::RegionPolicyChanged => {
                // The verdict depends on this device's IP, so
                // only a heartbeat can re-judge it.
                self.heartbeat(cx);
            }
            PushEvent::AccountBanned { note } => {
                if !self.account_email.is_empty() {
                    self.account_banned = true;
                    self.account_ban_note = note;
                    *self.activation_cache.borrow_mut() = None;
                    self.persist_license_state();
                    self.status = self.restriction_status();
                    cx.notify();
                }
            }
            PushEvent::MaintenanceChanged | PushEvent::VersionDisabledChanged => {
                // The verdict/message live in the heartbeat
                // answer; re-judge immediately.
                self.heartbeat(cx);
            }
            PushEvent::AccountUnbanned => {
                if self.account_banned {
                    self.account_banned = false;
                    self.account_ban_note.clear();
                    *self.activation_cache.borrow_mut() = None;
                    self.persist_license_state();
                    self.status = self.restriction_status();
                    cx.notify();
                    self.heartbeat(cx);
                }
            }
            PushEvent::Announcement {
                id,
                title,
                body,
                popup,
            } => {
                if !self.server_announcements.iter().any(|a| a.id == id) {
                    self.server_announcements.insert(
                        0,
                        ServerAnnouncement {
                            id,
                            title: title.clone(),
                            body,
                            popup,
                            // Segmented push: the heartbeat list
                            // never carries it, so the merge
                            // must keep it (see
                            // merge_server_announcements).
                            local_only: true,
                            ..Default::default()
                        },
                    );
                }
                self.status = tf("公告：{title}", &[("title", title)]).into();
                if popup {
                    self.set_open(true);
                }
                self.persist_license_state();
                cx.notify();
                self.heartbeat(cx);
            }
            PushEvent::FeedbackReply { id, reply } => {
                if !self.feedback_replies.iter().any(|r| r.id == id) {
                    self.feedback_replies.insert(
                        0,
                        FeedbackReply {
                            id,
                            body: String::new(),
                            reply,
                            reply_ms: now_ms(),
                        },
                    );
                }
                if !self.unread_reply_ids.contains(&id) {
                    self.unread_reply_ids.push(id);
                }
                self.status = t("发布者回复了你的反馈，在公告面板里查看").into();
                self.persist_license_state();
                cx.notify();
                self.heartbeat(cx);
            }
            PushEvent::GlobalActivationChanged {
                enabled,
                updated_ms,
            } => {
                // Apply the broadcast verdict immediately so
                // the flip lands without waiting a heartbeat
                // cycle, then re-heartbeat to confirm it and
                // re-anchor server time (the heartbeat answer
                // stays the single source of truth).
                if let Some(enabled) = enabled {
                    self.global_activation_enabled = enabled;
                    if updated_ms > 0 {
                        self.global_activation_updated_ms = updated_ms;
                    }
                    *self.activation_cache.borrow_mut() = None;
                    self.persist_license_state();
                    self.status = self.restriction_status();
                    cx.notify();
                }
                self.heartbeat(cx);
            }
            PushEvent::ConfigChanged { .. } => {
                // Min-version / rollout / announcement set or
                // trial/support/overrides changed server-side:
                // the push carries no values, so re-heartbeat
                // immediately and let the answer replace the
                // entitlement snapshot.
                self.heartbeat(cx);
            }
            PushEvent::TicketUpdate
            | PushEvent::GrantUpdated
            | PushEvent::ExperimentsChanged
            | PushEvent::RenewalConfigChanged => {
                self.heartbeat(cx);
            }
            PushEvent::RenewalReminder { message } => {
                self.status = if message.is_empty() {
                    self.renewal_reminder_text()
                        .unwrap_or_else(|| t("激活即将到期，记得续费").to_owned())
                        .into()
                } else {
                    message.into()
                };
                cx.notify();
                self.heartbeat(cx);
            }
        }
    }

    /// Persists ban/revocation/interval state the way the
    /// heartbeat answer handler does.
    fn persist_license_state(&self) {
        let mut state = self.client.state();
        state.ban = self.ban.clone();
        state.revoked_license_id = self.revoked_license_id.clone();
        state.heartbeat_interval_sec = self.heartbeat_interval_sec;
        state.region_block_message = self.region_block_message.clone();
        state.account_email = self.account_email.clone();
        state.account_token = self.account_token.clone();
        state.account_banned = self.account_banned;
        state.account_ban_note = self.account_ban_note.clone();
        state.account_entitled_until_ms = self.account_entitled_until_ms;
        state.server_announcements = self.server_announcements.clone();
        state.read_server_announcements = self.read_server_announcements.clone();
        state.feedback_replies = self.feedback_replies.clone();
        state.force_update_message = self.force_update_message.clone();
        state.min_version = self.min_version.clone();
        state.update_rollout_percent = self.update_rollout_percent;
        state.update_rollout_hit = self.update_rollout_hit;
        state.trial_until_ms = self.trial_until_ms;
        state.trial_days_left = self.trial_days_left;
        state.paid = self.paid;
        state.global_activation_enabled = self.global_activation_enabled;
        state.global_activation_updated_ms = self.global_activation_updated_ms;
        state.support = self.support.clone();
        state.feature_overrides = self.feature_overrides.clone();
        state.consumed_license_ids = self.consumed_license_ids.clone();
        state.account_entitlement_anchor_ms = self.account_entitlement_anchor_ms;
        state.pending_usage = self.pending_usage.clone();
        state.experiment_variants = self.experiment_variants.clone();
        state.invite_disabled = self.invite_disabled;
        state.invite_reward_days = self.invite_reward_days;
        state.grant_expires_ms = self.grant_expires_ms;
        state.renewal_remind_days = self.renewal_remind_days;
        state.renewal_purchase_url = self.renewal_purchase_url.clone();
        state.renewal_reminded_for_ms = self.renewal_reminded_for_ms;
        state.blacklist_entries = self.blacklist_entries.clone();
        state.blacklist_hash = self.blacklist_hash.clone();
        state.blacklist_public_key = self.blacklist_public_key.clone();
        state.maintenance_enabled = self.server_maintenance_enabled;
        state.maintenance_message = self.server_maintenance_message.clone();
        state.version_disabled = self.version_disabled;
        state.version_disabled_message = self.version_disabled_message.clone();
        state.account_delete_requested_ms = self.account_delete_requested_ms;
        state.account_username = self.account_username.clone();
        state.account_avatar = self.account_avatar.clone();
        state.entry_visibility = self.entry_visibility;
        let _ = self.client.save_state(&state);
    }

    /// Unread server announcements (popup ones pop, banner ones
    /// show in the panel; read ones never pop again).
    pub fn unread_server_announcements(&self) -> Vec<&ServerAnnouncement> {
        self.server_announcements
            .iter()
            .filter(|a| !self.read_server_announcements.contains(&a.id))
            .collect()
    }

    pub fn server_announcements(&self) -> &[ServerAnnouncement] {
        &self.server_announcements
    }

    pub fn feedback_replies(&self) -> &[FeedbackReply] {
        &self.feedback_replies
    }

    pub fn unread_reply_count(&self) -> usize {
        self.unread_reply_ids.len()
    }

    /// Marks server announcements + replies read (panel opened /
    /// popup dismissed) and tells the server about replies.
    pub fn mark_server_notices_read(&mut self, cx: &mut Context<Self>) {
        for announcement in &self.server_announcements {
            if !self.read_server_announcements.contains(&announcement.id) {
                self.read_server_announcements.push(announcement.id);
            }
        }
        let reply_ids = std::mem::take(&mut self.unread_reply_ids);
        self.persist_license_state();
        if !reply_ids.is_empty()
            && let Some(endpoint) = self.server_endpoint()
        {
            let device_code = self.device_code.clone();
            cx.background_spawn(async move {
                let _ = post_feedback_reply_read(&endpoint, &device_code, &reply_ids);
            })
            .detach();
        }
        cx.notify();
    }

    /// Forced-upgrade message while below the publisher minimum.
    pub fn force_update(&self) -> Option<&str> {
        (!self.force_update_message.is_empty()).then_some(&self.force_update_message)
    }

    pub fn min_version(&self) -> &str {
        &self.min_version
    }

    /// Number of unread announcements, for the menu-bar bell badge.
    pub fn unread_count(&self) -> usize {
        self.unread().count()
            + self.unread_server_announcements().len()
            + self.unread_reply_ids.len()
    }

    /// Opens or closes the announcement list (menu-bar bell entry point).
    /// Always toggles, even with no announcements: the panel then
    /// shows 暂无公告 instead of the click doing nothing. The host
    /// forwards its effective animation mode so the panel obeys the
    /// same 完整/减弱/关闭 switch (and remote gate) as every other
    /// surface. Toggling mid-animation interrupts and retargets
    /// from the current pose — exits never queue behind entrances.
    pub fn toggle_announcements(&mut self, mode: AnimationMode, cx: &mut Context<Self>) {
        self.animation_mode = mode;
        if self.open && !self.panel_closing {
            self.close_panel(cx);
        } else {
            // Closed, or closing and clicked again: (re)open from
            // wherever the exit had got to.
            self.set_open(true);
        }
        cx.notify();
    }

    /// Starts the exit leg (bell toggle / × button): the panel
    /// slides back up into the bell and fades, then unmounts.
    /// Closing = seen, so server notices are marked read now, but
    /// the list/detail cleanup waits for the exit to finish.
    fn close_panel(&mut self, cx: &mut Context<Self>) {
        if !self.open || self.panel_closing {
            return;
        }
        self.mark_server_notices_read(cx);
        let from = current_visibility(
            self.panel_from,
            self.panel_to,
            self.panel_started,
            self.panel_duration_ms,
        );
        self.panel_closing = true;
        self.panel_gen += 1;
        let generation = self.panel_gen;
        self.panel_from = from;
        self.panel_to = 0.;
        self.panel_started = Some(std::time::Instant::now());
        // Exit duration scales with the distance left to travel,
        // so interrupting an entrance still exits briskly.
        let full = scaled_ms(PANEL_EXIT_MS, self.animation_mode);
        self.panel_duration_ms = ((full as f32 * from.max(0.15)) as u64).max(1);
        let duration = self.panel_duration_ms;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(duration))
                .await;
            let _ = this.update(cx, |this, cx| {
                // A reopen bumped the generation: this exit is stale.
                if this.panel_gen == generation && this.panel_closing {
                    this.panel_closing = false;
                    this.open = false;
                    this.panel_from = 0.;
                    this.panel_to = 0.;
                    this.panel_started = None;
                    // Deferred cleanup: next open, this viewing's
                    // unread are history, and the list (not a
                    // stale detail) is what greets the user.
                    this.just_read.clear();
                    this.selected = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Current version, for the settings panel.
    pub fn version(&self) -> String {
        self.client.version.to_string()
    }

    /// Human-readable update status (e.g. online features disabled
    /// because no signing key is configured yet); empty when all is well.
    pub fn status(&self) -> &SharedString {
        &self.status
    }

    pub fn phase(&self) -> UpdatePhase {
        match &self.phase {
            Phase::Idle => UpdatePhase::Idle,
            Phase::Available(release) => UpdatePhase::Available {
                version: release.version.to_string(),
                notes: release.notes.clone(),
            },
            Phase::Downloading { downloaded, total } => UpdatePhase::Downloading {
                downloaded: downloaded.load(Ordering::Relaxed),
                total: total.load(Ordering::Relaxed),
            },
            Phase::Ready => UpdatePhase::Ready,
        }
    }

    /// Announcement list element while open or exiting; `None` when
    /// fully closed, so the host's main UI carries no resident
    /// update/announcement row. The entrance/exit wrapper lives
    /// here (not in the host) so both desktop programs get the
    /// paired motion: in from the bell above, back out the same
    /// way, keyed by generation so an interrupt restarts the leg
    /// from the current pose.
    pub fn announcement_panel(&self, cx: &App) -> Option<AnyElement> {
        if !self.open {
            return None;
        }
        let mode = self.animation_mode;
        let (from, to) = (self.panel_from, self.panel_to);
        Some(
            div()
                .with_animation(
                    ("announcement-panel-motion", self.panel_gen as usize),
                    Animation::new(Duration::from_millis(self.panel_duration_ms.max(1))),
                    move |element, t| {
                        let (dy, opacity) = panel_pose(panel_visibility(from, to, t), mode);
                        element.mt(px(dy)).opacity(opacity)
                    },
                )
                .child(self.announcement_list(cx))
                .into_any_element(),
        )
    }

    /// One feature's verdict at the dispatch layer: the signed
    /// manifest is the master switch, the heartbeat
    /// `feature_overrides` kill list can only force a feature
    /// off on top of it, and an A/B experiment on the feature
    /// makes the variant authoritative over the manifest
    /// (B = new behaviour on, A = control off; a server kill
    /// still beats B — see `experiment_allows`).
    pub fn feature(&self, id: &str) -> bool {
        // Invite campaign off server-side: the invite entry
        // points close too (claim would only fail server-side).
        if id == "invite_friends" && self.invite_disabled {
            return false;
        }
        experiment_allows(
            self.manifest.feature_enabled_for(
                id,
                &self.client.version,
                &self.install_id,
                &self.device_code,
            ),
            self.feature_overrides.get(id).copied(),
            self.experiment_variant_b(id),
        )
    }

    /// Invite campaign state for settings copy: (enabled,
    /// reward days; 0 = server has not said yet).
    pub fn invite_campaign(&self) -> (bool, u64) {
        (!self.invite_disabled, self.invite_reward_days)
    }

    pub fn device_code(&self) -> &str {
        &self.device_code
    }

    /// Maintenance message while maintenance mode is on.
    pub fn maintenance(&self) -> Option<&str> {
        self.manifest
            .maintenance
            .as_ref()
            .map(|maintenance| maintenance.message.as_str())
    }

    /// Server maintenance message while the backend reports
    /// maintenance mode (heartbeat verdict, persisted offline);
    /// `Some("")` when enabled without a publisher message.
    pub fn server_maintenance(&self) -> Option<&str> {
        self.server_maintenance_enabled
            .then_some(&self.server_maintenance_message)
    }

    /// Publisher message while this build is disabled
    /// server-side (forced upgrade); `Some("")` when disabled
    /// without a message.
    pub fn version_disabled(&self) -> Option<&str> {
        self.version_disabled
            .then_some(&self.version_disabled_message)
    }

    /// Pending account deletion request time (unix ms, 0 =
    /// none): the account is in its cooling-off period.
    pub fn account_delete_requested_ms(&self) -> u64 {
        self.account_delete_requested_ms
    }

    /// FAQ entries matched to the last feedback send.
    pub fn feedback_suggestions(&self) -> &[Faq] {
        &self.feedback_suggestions
    }

    /// Blacklist note when this device is blocked from updates.
    pub fn blacklist_note(&self) -> Option<&str> {
        self.manifest
            .blacklisted(&self.device_code)
            .map(|entry| entry.note.as_str())
    }

    /// The effective ban right now, if any. Expired timed bans
    /// stop applying by themselves.
    pub fn ban(&self) -> Option<BanInfo> {
        self.ban
            .clone()
            .filter(|ban| ban.is_active(now_ms()))
            .or_else(|| {
                self.manifest
                    .active_ban(&self.device_code, now_ms())
                    .map(|entry| BanInfo {
                        note: entry.note.clone(),
                        until_ms: entry.until_ms,
                    })
            })
    }

    pub fn is_banned(&self) -> bool {
        self.ban().is_some()
    }

    /// Publisher message while the region service policy blocks
    /// this device's IP region; `None` when allowed.
    pub fn region_block(&self) -> Option<&str> {
        (!self.region_block_message.is_empty()).then_some(&self.region_block_message)
    }

    /// Logged-in account email; empty = logged out.
    pub fn account_email(&self) -> &str {
        &self.account_email
    }

    pub fn account_token(&self) -> &str {
        &self.account_token
    }

    /// Publisher note while the account is banned; `None` when
    /// logged out or in good standing. The host shows the
    /// account-banned screen while this is set.
    pub fn account_ban(&self) -> Option<&str> {
        (!self.account_email.is_empty() && self.account_banned).then_some(&self.account_ban_note)
    }

    pub fn account_info(&self) -> Option<&AccountInfo> {
        self.account_info.as_ref()
    }

    /// Display name of the logged-in account (empty = logged
    /// out or old worker; settings falls back to the email).
    pub fn account_username(&self) -> &str {
        &self.account_username
    }

    /// Avatar data URL (empty = mint letter avatar).
    pub fn account_avatar(&self) -> &str {
        &self.account_avatar
    }

    /// Whether login/register/activation entries are shown.
    /// Display only: a logged-in account always keeps its UI.
    pub fn entry_visibility(&self) -> EntryVisibility {
        self.entry_visibility
    }

    /// Whether account-bound licenses currently unlock pro
    /// features here (logged in, not banned, entitlement live).
    pub fn account_entitled(&self) -> bool {
        if self.account_email.is_empty()
            || self.account_banned
            || self.account_entitled_until_ms == 0
        {
            return false;
        }
        // Same server-anchored clock rules as activation codes:
        // rolling the local clock back cannot freeze or extend
        // the entitlement, and past the offline grace (7 days,
        // permanent entitlements included) it pauses until the
        // next successful heartbeat re-verifies it. The grace
        // anchor is the last heartbeat, or the login/refresh
        // that confirmed the entitlement when no heartbeat has
        // landed yet.
        match self.entitlement_now() {
            Ok(now) => self.account_entitled_until_ms > now,
            Err(_) => false,
        }
    }

    /// Account entitlement expiry (0 = none, u64::MAX =
    /// permanent), for the settings activation status line.
    pub fn account_entitled_until_ms(&self) -> u64 {
        self.account_entitled_until_ms
    }

    /// Records a fresh register/login outcome and persists it.
    pub fn set_account(&mut self, outcome: &AuthOutcome, cx: &mut Context<Self>) {
        self.account_token = outcome.token.clone();
        self.apply_account_info(outcome.info.clone());
        self.persist_license_state();
        self.status = self.restriction_status();
        cx.notify();
        self.heartbeat(cx);
    }

    /// Records a refreshed account snapshot (me/bind/unbind).
    pub fn apply_account_info(&mut self, info: AccountInfo) {
        self.account_email = info.email.clone();
        // An old worker sends no profile: keep what we have
        // instead of blanking the username/avatar.
        if !info.username.is_empty() {
            self.account_username = info.username.clone();
        }
        if !info.username.is_empty() {
            self.account_avatar = info.avatar.clone();
            self.account_avatar_hash = info.avatar_hash.clone();
        }
        self.account_banned = info.banned;
        if !info.banned {
            self.account_ban_note.clear();
        }
        self.account_entitled_until_ms = if !info.entitled {
            0
        } else if info.permanent {
            u64::MAX
        } else {
            info.expires_ms.unwrap_or(0)
        };
        self.account_delete_requested_ms = info.delete_requested_ms;
        // Fresh online confirmation restarts the offline grace.
        self.account_entitlement_anchor_ms = if info.entitled { now_ms() } else { 0 };
        self.account_info = Some(info);
        *self.activation_cache.borrow_mut() = None;
    }

    /// Local logout: forgets the session (the host also tells
    /// the server, best-effort).
    pub fn clear_account(&mut self, cx: &mut Context<Self>) {
        self.account_email.clear();
        self.account_token.clear();
        self.account_username.clear();
        self.account_avatar.clear();
        self.account_avatar_hash.clear();
        self.account_banned = false;
        self.account_ban_note.clear();
        self.account_entitled_until_ms = 0;
        self.account_entitlement_anchor_ms = 0;
        self.account_delete_requested_ms = 0;
        self.account_info = None;
        *self.activation_cache.borrow_mut() = None;
        self.persist_license_state();
        self.status = self.restriction_status();
        cx.notify();
    }

    /// Self-integrity verdict (see [`IntegrityStatus`]).
    pub fn integrity(&self) -> IntegrityStatus {
        self.integrity
    }

    pub fn integrity_mismatch(&self) -> bool {
        self.integrity == IntegrityStatus::Mismatch
    }

    /// Self-compiled / pre-release build (version not in the
    /// signed manifest): noted in the status line only, never
    /// restricted like a mismatch.
    pub fn integrity_unofficial(&self) -> bool {
        self.integrity == IntegrityStatus::Unofficial
    }

    /// Recomputes the self-integrity verdict in the background
    /// (hashing the exe must not stall startup) and reports it
    /// with a heartbeat once known. Debug builds skip inside
    /// `verify_integrity`, so development is never flagged.
    pub fn check_integrity(&mut self, cx: &mut Context<Self>) {
        if self.client.product() != Product::Editor {
            return;
        }
        let exe = self.exe.clone();
        let manifest = self.manifest.clone();
        let product = self.client.product();
        let version = self.client.version.clone();
        let check = cx.background_spawn(async move {
            verify_integrity(&exe, &manifest, product, &version, cfg!(debug_assertions))
        });
        cx.spawn(async move |this, cx| {
            let status = check.await;
            {
                this.update(cx, |this, cx| {
                    if this.integrity != status {
                        this.integrity = status;
                        this.status = this.restriction_status();
                        cx.notify();
                        // Report the fresh verdict right away
                        // instead of waiting out the interval.
                        this.heartbeat(cx);
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    /// Host forwards the stored activation code (startup and after
    /// activating) so heartbeats carry its license id.
    pub fn set_activation_code(&mut self, code: String) {
        self.activation_code = code;
        *self.activation_cache.borrow_mut() = None;
        // The code currently in force is by definition consumed:
        // seed the set so re-entering it (including codes
        // activated before consumed-tracking existed) can never
        // stack its duration a second time.
        if let Ok(activation) = verify_activation_code(
            &self.activation_code,
            &self.client.activation_public_key(),
            &self.device_code,
            0,
        ) {
            let identity = Self::license_identity(&activation, &self.activation_code);
            if !self.consumed_license_ids.contains(&identity) {
                self.consumed_license_ids.push(identity);
                let mut state = self.client.state();
                state.consumed_license_ids = self.consumed_license_ids.clone();
                let _ = self.client.save_state(&state);
            }
        }
        // First sight of a code that has never reached the server
        // starts its 7-day offline grace clock.
        let hash = code_hash(&self.activation_code);
        if !self.activation_code.trim().is_empty() && hash != self.grace_code_hash {
            self.grace_code_hash = hash;
            self.grace_start_ms = now_ms();
            let mut state = self.client.state();
            state.grace_code_hash = self.grace_code_hash.clone();
            state.grace_start_ms = self.grace_start_ms;
            let _ = self.client.save_state(&state);
        }
    }

    /// Last server time a heartbeat confirmed (0 = never online),
    /// for the settings activation status line.
    pub fn last_server_time_ms(&self) -> u64 {
        self.last_server_time_ms
    }

    /// One license heartbeat now (launch, then at the
    /// publisher-configured interval, and the
    /// banned screen's recheck button). Sends device code, version,
    /// system and license id to the backend; the answer updates the
    /// ban/revocation state and is persisted for offline reopen.
    /// Network failure keeps the last known verdict.
    pub fn heartbeat(&mut self, cx: &mut Context<Self>) {
        if self.client.product() != Product::Editor {
            return;
        }
        let Some(endpoint) = self.server_endpoint() else {
            return;
        };
        // Signature-only parse for the license id: even when the
        // offline grace has expired or the clock looks tampered,
        // the heartbeat must still carry the id so revocation is
        // checked and a successful round-trip restores validity.
        let license_id = verify_activation_code(
            &self.activation_code,
            &self.client.activation_public_key(),
            &self.device_code,
            0,
        )
        .map(|activation| activation.license_id)
        .unwrap_or_default();
        let heartbeat = Heartbeat {
            device_code: self.device_code.clone(),
            version: self.client.version.to_string(),
            product: self.client.product().key().into(),
            os: os_description(),
            arch: std::env::consts::ARCH.into(),
            license_id: license_id.clone(),
            timezone: local_timezone(),
            tz_offset_min: local_tz_offset_min(),
            integrity: self.integrity.as_str().into(),
            usage: if self.usage_stats_enabled {
                self.pending_usage.clone()
            } else {
                Default::default()
            },
            blacklist_hash: self.blacklist_hash.clone(),
        };
        let token = self.account_token.clone();
        let sent_usage = heartbeat.usage.clone();
        let send =
            cx.background_spawn(async move { post_heartbeat_as(&endpoint, &heartbeat, &token) });
        cx.spawn(async move |this, cx| {
            // A failed heartbeat keeps the last verdict, but say
            // so: silently keeping "not activated" while the
            // publisher flipped global activation on reads as
            // the switch not working. The next beat retries.
            let Ok(status) = send.await else {
                this.update(cx, |this, cx| {
                    if !this.global_activation_active_now() {
                        this.status =
                            t("连不上服务器，激活状态还没更新：开着 VPN/代理后会自动重试").into();
                        cx.notify();
                    }
                })
                .ok();
                return;
            };
            {
                this.update(cx, |this, cx| {
                    this.ban = status.ban();
                    this.region_block_message = if status.region_blocked {
                        if status.region_message.is_empty() {
                            t("该地区暂未开放，如有疑问请联系发布者").to_owned()
                        } else {
                            status.region_message.clone()
                        }
                    } else {
                        String::new()
                    };
                    if status.activation_revoked && !license_id.is_empty() {
                        this.revoked_license_id = license_id.clone();
                    } else if this.revoked_license_id == license_id {
                        this.revoked_license_id.clear();
                    }
                    *this.activation_cache.borrow_mut() = None;
                    if status.heartbeat_interval_sec > 0 {
                        this.heartbeat_interval_sec = status.heartbeat_interval_sec;
                    }
                    if status.entitlements_present {
                        this.trial_until_ms = status.trial_until_ms;
                        this.trial_days_left = status.trial_days_left;
                        this.paid = status.paid;
                        this.support = status.support.clone();
                        this.feature_overrides = status.feature_overrides.clone();
                    }
                    if status.server_time_ms > 0 {
                        this.server_anchor =
                            Some((status.server_time_ms, std::time::Instant::now()));
                        this.last_server_time_ms = status.server_time_ms;
                        this.last_heartbeat_local_ms = now_ms();
                    }
                    this.server_maintenance_enabled = status.maintenance_enabled;
                    this.server_maintenance_message = status.maintenance_message.clone();
                    this.version_disabled = status.version_disabled;
                    this.version_disabled_message = status.version_disabled_message.clone();
                    if let Some(visibility) = status.entry_visibility {
                        this.entry_visibility = visibility;
                    }
                    if status.account_session_invalid {
                        // Token revoked/expired server-side
                        // (logout elsewhere, password reset,
                        // unbind): drop to logged-out locally.
                        this.account_email.clear();
                        this.account_token.clear();
                        this.account_username.clear();
                        this.account_avatar.clear();
                        this.account_avatar_hash.clear();
                        this.account_banned = false;
                        this.account_ban_note.clear();
                        this.account_entitled_until_ms = 0;
                        this.account_entitlement_anchor_ms = 0;
                        this.account_delete_requested_ms = 0;
                        this.account_info = None;
                    } else if status.account_present {
                        if !status.account_username.is_empty() {
                            this.account_username = status.account_username.clone();
                        }
                        // Avatar changed elsewhere (hash differs,
                        // including cleared -> ""): refetch the
                        // profile once in the background. The
                        // known hash updates first so repeated
                        // heartbeats do not refetch in a loop;
                        // a failed fetch retries next heartbeat
                        // only if the hash changes again or the
                        // user refreshes in settings.
                        if status
                            .account_avatar_hash
                            .as_deref()
                            .is_some_and(|hash| hash != this.account_avatar_hash)
                            && !this.profile_refreshing
                            && !this.account_token.is_empty()
                        {
                            this.account_avatar_hash =
                                status.account_avatar_hash.clone().unwrap_or_default();
                            if this.account_avatar_hash.is_empty() {
                                this.account_avatar.clear();
                            } else if let Some(endpoint) = this.server_endpoint() {
                                this.profile_refreshing = true;
                                let token = this.account_token.clone();
                                let fetch = cx
                                    .background_spawn(async move { account_me(&endpoint, &token) });
                                cx.spawn(async move |this, cx| {
                                    let result = fetch.await;
                                    this.update(cx, |this, cx| {
                                        this.profile_refreshing = false;
                                        if let Ok(info) = result {
                                            this.apply_account_info(info);
                                            this.persist_license_state();
                                        }
                                        cx.notify();
                                    })
                                    .ok();
                                })
                                .detach();
                            }
                        }
                        this.account_delete_requested_ms = status.account_delete_requested_ms;
                        this.account_banned = status.account_banned;
                        this.account_ban_note = status.account_ban_note.clone();
                        this.account_entitled_until_ms = if !status.account_entitled {
                            0
                        } else if status.account_permanent {
                            u64::MAX
                        } else {
                            status.account_expires_ms.unwrap_or(0)
                        };
                        // Heartbeat confirmation restarts the
                        // offline grace for the entitlement.
                        this.account_entitlement_anchor_ms =
                            if status.account_entitled { now_ms() } else { 0 };
                    }
                    // Merge, never replace wholesale: segmented
                    // push announcements are local-only and the
                    // heartbeat list does not carry them.
                    this.server_announcements = merge_server_announcements(
                        &this.server_announcements,
                        status.announcements.clone(),
                    );
                    for reply in &status.feedback_replies {
                        if !this.feedback_replies.iter().any(|r| r.id == reply.id) {
                            this.feedback_replies.insert(0, reply.clone());
                        }
                        if !this.unread_reply_ids.contains(&reply.id) {
                            this.unread_reply_ids.push(reply.id);
                        }
                    }
                    this.force_update_message = if status.force_update {
                        if status.force_update_message.is_empty() {
                            t("当前版本过低，请升级后继续使用").to_owned()
                        } else {
                            status.force_update_message.clone()
                        }
                    } else {
                        String::new()
                    };
                    this.min_version = status.min_version.clone();
                    this.update_rollout_percent = status.update_rollout_percent;
                    this.update_rollout_hit = status.update_rollout_hit;
                    this.offer();
                    if this.unread_server_announcements().iter().any(|a| a.popup) {
                        this.set_open(true);
                    }
                    // Usage counts the server just accepted are
                    // dropped; counts recorded meanwhile stay.
                    for (feature, count) in &sent_usage {
                        if let Some(pending) = this.pending_usage.get_mut(feature) {
                            *pending = pending.saturating_sub(*count);
                            if *pending == 0 {
                                this.pending_usage.remove(feature);
                            }
                        }
                    }
                    // Option distinguishes "field absent" (old
                    // worker: keep) from "present but empty"
                    // (server cleared it: drop the local copy).
                    if let Some(experiments) = &status.experiments {
                        this.experiment_variants = experiments
                            .iter()
                            .map(|e| (e.feature.clone(), e.variant.clone()))
                            .collect();
                    }
                    this.grant_expires_ms = status.grant_expires_ms;
                    *this.activation_cache.borrow_mut() = None;
                    if let Some((remind_days, purchase_url)) = &status.renewal {
                        this.renewal_remind_days = *remind_days;
                        this.renewal_purchase_url = purchase_url.clone();
                    }
                    if let Some(entries) = &status.blacklist {
                        this.blacklist_entries = entries.clone();
                    }
                    if !status.blacklist_hash.is_empty() {
                        this.blacklist_hash = status.blacklist_hash.clone();
                    }
                    // A synced/imported blacklist naming this
                    // device bans it offline too.
                    if this.ban.is_none() {
                        this.ban = blacklist_ban(
                            &this.blacklist_entries,
                            &this.device_code.clone(),
                            now_ms(),
                        );
                    }
                    if let Some(tickets) = &status.tickets {
                        this.tickets = tickets.clone();
                    }
                    if let Some((enabled, reward_days)) = status.invite {
                        this.invite_disabled = !enabled;
                        this.invite_reward_days = reward_days;
                    }
                    if let Some((enabled, updated_ms)) = status.global_activation {
                        this.global_activation_enabled = enabled;
                        this.global_activation_updated_ms = updated_ms;
                        *this.activation_cache.borrow_mut() = None;
                    }
                    if let Some(reminder) = this.renewal_reminder_text() {
                        this.status = reminder.into();
                        cx.notify();
                    }
                    let mut state = this.client.state();
                    state.account_email = this.account_email.clone();
                    state.account_token = this.account_token.clone();
                    state.account_banned = this.account_banned;
                    state.account_ban_note = this.account_ban_note.clone();
                    state.account_entitled_until_ms = this.account_entitled_until_ms;
                    state.ban = this.ban.clone();
                    state.revoked_license_id = this.revoked_license_id.clone();
                    state.last_server_time_ms = this.last_server_time_ms;
                    state.last_heartbeat_local_ms = this.last_heartbeat_local_ms;
                    state.heartbeat_interval_sec = this.heartbeat_interval_sec;
                    state.region_block_message = this.region_block_message.clone();
                    state.server_announcements = this.server_announcements.clone();
                    state.read_server_announcements = this.read_server_announcements.clone();
                    state.feedback_replies = this.feedback_replies.clone();
                    state.force_update_message = this.force_update_message.clone();
                    state.min_version = this.min_version.clone();
                    state.update_rollout_percent = this.update_rollout_percent;
                    state.update_rollout_hit = this.update_rollout_hit;
                    state.trial_until_ms = this.trial_until_ms;
                    state.trial_days_left = this.trial_days_left;
                    state.paid = this.paid;
                    state.global_activation_enabled = this.global_activation_enabled;
                    state.global_activation_updated_ms = this.global_activation_updated_ms;
                    state.consumed_license_ids = this.consumed_license_ids.clone();
                    state.account_entitlement_anchor_ms = this.account_entitlement_anchor_ms;
                    state.support = this.support.clone();
                    state.feature_overrides = this.feature_overrides.clone();
                    state.pending_usage = this.pending_usage.clone();
                    state.experiment_variants = this.experiment_variants.clone();
                    state.invite_disabled = this.invite_disabled;
                    state.invite_reward_days = this.invite_reward_days;
                    state.grant_expires_ms = this.grant_expires_ms;
                    state.renewal_remind_days = this.renewal_remind_days;
                    state.renewal_purchase_url = this.renewal_purchase_url.clone();
                    state.renewal_reminded_for_ms = this.renewal_reminded_for_ms;
                    state.blacklist_entries = this.blacklist_entries.clone();
                    state.blacklist_hash = this.blacklist_hash.clone();
                    state.maintenance_enabled = this.server_maintenance_enabled;
                    state.maintenance_message = this.server_maintenance_message.clone();
                    state.version_disabled = this.version_disabled;
                    state.version_disabled_message = this.version_disabled_message.clone();
                    state.account_delete_requested_ms = this.account_delete_requested_ms;
                    state.account_username = this.account_username.clone();
                    state.account_avatar = this.account_avatar.clone();
                    state.entry_visibility = this.entry_visibility;
                    let _ = this.client.save_state(&state);
                    this.status = this.restriction_status();
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    pub fn updates_paused(&self) -> bool {
        self.manifest.updates_paused
    }

    /// Remote configuration value (`require_activation`,
    /// `check_interval_minutes`, `support_url`, …).
    pub fn config(&self, key: &str) -> Option<&str> {
        self.manifest.config(key)
    }

    pub fn config_bool(&self, key: &str) -> bool {
        self.manifest.config_bool(key)
    }

    /// Reporting/feedback server endpoint from the manifest, if the
    /// publisher has configured one.
    pub fn server_endpoint(&self) -> Option<String> {
        if let Some(endpoint) = &self.endpoint_override {
            let endpoint = endpoint.trim().trim_end_matches('/');
            // Empty means "use the built-in default", NOT off:
            // settings files saved before the default existed
            // carry "", and treating that as off silently killed
            // the heartbeat — every admin control (ban, global
            // activation, announcements) stopped landing with no
            // visible reason. Only an explicit "off" disables.
            if endpoint.eq_ignore_ascii_case("off") {
                return None;
            }
            if !endpoint.is_empty() {
                return Some(endpoint.to_owned());
            }
        }
        self.manifest
            .server
            .as_ref()
            .map(|server| server.endpoint.clone())
            .or_else(|| Some(eirvan_settings::DEFAULT_SERVER_ENDPOINT.to_owned()))
    }

    /// Host forwards the settings server address (empty = built-in default, "off" = disabled).
    pub fn set_server_endpoint(&mut self, endpoint: String) {
        self.endpoint_override = Some(endpoint);
        self.sync_push_endpoint();
    }

    fn check_interval(&self) -> Duration {
        self.config("check_interval_minutes")
            .and_then(|value| value.trim().parse::<u64>().ok())
            .map(|minutes| Duration::from_secs(minutes.clamp(1, 1440) * 60))
            .unwrap_or(INTERVAL)
    }

    /// Host forwards the settings toggle. Turning it on reports
    /// once right away (if a server is configured); turning it off
    /// stops all reporting immediately.
    pub fn set_report_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.report_enabled = enabled;
        if enabled {
            self.maybe_report(cx, true);
        }
    }

    /// Reports device code + version at most once a day, only while
    /// the user switch is on and a server endpoint is configured.
    fn maybe_report(&mut self, cx: &mut Context<Self>, force: bool) {
        if !self.report_enabled {
            return;
        }
        let Some(endpoint) = self.server_endpoint() else {
            return;
        };
        let state = self.client.state();
        if !force && now_ms().saturating_sub(state.last_report_ms) < 24 * 60 * 60 * 1000 {
            return;
        }
        let client = self.client.clone();
        let device_code = self.device_code.clone();
        let version = self.client.version.clone();
        let send = cx.background_spawn(async move {
            post_report(&endpoint, &device_code, &version).map(|()| client)
        });
        cx.spawn(async move |_, _| {
            if let Ok(client) = send.await {
                let mut state = client.state();
                state.last_report_ms = now_ms();
                let _ = client.save_state(&state);
            }
        })
        .detach();
    }

    /// Sends user feedback. With no server configured (or on send
    /// failure) it is kept in a local outbox and flushed when a
    /// server appears; the status line says which happened.
    pub fn send_feedback(&mut self, body: String, cx: &mut Context<Self>) {
        let feedback = Feedback {
            device_code: self.device_code.clone(),
            version: self.client.version.to_string(),
            body,
            contact: String::new(),
            sent_at_ms: now_ms(),
        };
        let Some(endpoint) = self.server_endpoint() else {
            match self.client.stash_feedback(&feedback) {
                Ok(()) => {
                    self.status = t("反馈已保存在本机（服务器尚未配置，配置后会自动发送）").into()
                }
                Err(error) => {
                    self.status =
                        tf("反馈保存失败：{error}", &[("error", error.to_string())]).into()
                }
            }
            cx.notify();
            return;
        };
        let client = self.client.clone();
        let send = cx.background_spawn(async move {
            let result = post_feedback_outcome(&endpoint, &feedback);
            if result.is_err() {
                let _ = client.stash_feedback(&feedback);
            }
            result
        });
        cx.spawn(async move |this, cx| {
            let result = send.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(outcome) => {
                        this.feedback_suggestions = outcome.faq_suggestions;
                        this.status = t("反馈已发送，谢谢").into();
                    }
                    Err(_) => {
                        this.feedback_suggestions.clear();
                        this.status = t("反馈发送失败，已保存在本机，稍后自动重试").into();
                    }
                }
                cx.notify();
            })
        })
        .detach();
        self.status = t("正在发送反馈…").into();
        cx.notify();
    }

    /// Sends one crash log through the reserved crash-report
    /// endpoint (`{endpoint}/crash`). With no server configured
    /// (or on send failure) it is kept in a local outbox and
    /// flushed when a server appears; the status line says which
    /// happened, plainly. Only ever called from the user's
    /// explicit 一键发送 click — the panic hook never sends.
    pub fn send_crash_report(&mut self, log: String, cx: &mut Context<Self>) {
        let report = CrashReport {
            device_code: self.device_code.clone(),
            version: self.client.version.to_string(),
            log,
            sent_at_ms: now_ms(),
        };
        let Some(endpoint) = self.server_endpoint() else {
            match self.client.stash_crash(&report) {
                Ok(()) => {
                    self.status =
                        t("崩溃日志已保存在本机（服务器尚未配置，配置后会自动发送）").into()
                }
                Err(error) => {
                    self.status =
                        tf("崩溃日志保存失败：{error}", &[("error", error.to_string())]).into()
                }
            }
            cx.notify();
            return;
        };
        let client = self.client.clone();
        let send = cx.background_spawn(async move {
            let result = post_crash(&endpoint, &report);
            if result.is_err() {
                let _ = client.stash_crash(&report);
            }
            result
        });
        cx.spawn(async move |this, cx| {
            let result = send.await;
            this.update(cx, |this, cx| {
                this.status = match result {
                    Ok(()) => t("崩溃日志已发送，谢谢").into(),
                    Err(_) => t("崩溃日志发送失败，已保存在本机，稍后自动重试").into(),
                };
                cx.notify();
            })
        })
        .detach();
        self.status = t("正在发送崩溃日志…").into();
        cx.notify();
    }

    /// Flushes locally-stashed crash reports once a server is
    /// configured.
    fn flush_crash(&mut self, cx: &mut Context<Self>) {
        let Some(endpoint) = self.server_endpoint() else {
            return;
        };
        let pending = self.client.pending_crash();
        if pending.is_empty() {
            return;
        }
        let client = self.client.clone();
        let send = cx.background_spawn(async move {
            for report in &pending {
                post_crash(&endpoint, report)?;
            }
            client.clear_crash_outbox();
            Ok::<(), eirvan_update::ClientError>(())
        });
        cx.spawn(async move |_, _| {
            let _ = send.await;
        })
        .detach();
    }

    /// Flushes locally-stashed feedback once a server is configured.
    fn flush_feedback(&mut self, cx: &mut Context<Self>) {
        let Some(endpoint) = self.server_endpoint() else {
            return;
        };
        let pending = self.client.pending_feedback();
        if pending.is_empty() {
            return;
        }
        let client = self.client.clone();
        let send = cx.background_spawn(async move {
            for feedback in &pending {
                post_feedback(&endpoint, feedback)?;
            }
            client.clear_feedback_outbox();
            Ok::<(), eirvan_update::ClientError>(())
        });
        cx.spawn(async move |_, _| {
            let _ = send.await;
        })
        .detach();
    }

    /// Verifies an activation code for this device (offline
    /// signature check; a backend-revoked license id also fails).
    pub fn verify_activation(&self, code: &str) -> Result<Activation, String> {
        let now = now_ms();
        if let Some((cached_code, result, checked_ms)) = self.activation_cache.borrow().as_ref()
            && cached_code == code
            && now.saturating_sub(*checked_ms) < 60_000
        {
            return result.clone();
        }
        let result = self.verify_activation_uncached(code, now);
        *self.activation_cache.borrow_mut() = Some((code.to_owned(), result.clone(), now));
        result
    }

    fn verify_activation_uncached(&self, code: &str, now: u64) -> Result<Activation, String> {
        // Signature/product/device first (expiry judged below
        // against server-anchored time, so parse with now=0).
        let mut activation = verify_activation_code(
            code,
            &self.client.activation_public_key(),
            &self.device_code,
            0,
        )
        .map_err(|error| error.to_string())?;
        if !activation.license_id.is_empty() && activation.license_id == self.revoked_license_id {
            return Err(t("激活码已被发布者吊销").to_owned());
        }
        // Same-machine renewal extension recorded when a new timed
        // code was entered while the old one was still valid.
        if activation.license_id == self.renewed_license_id
            && self.renewed_until_ms > activation.expires_at_ms.unwrap_or(0)
            && activation.expires_at_ms.is_some()
        {
            activation.expires_at_ms = Some(self.renewed_until_ms);
        }
        let duration_ms = activation
            .expires_at_ms
            .map(|expires| expires.saturating_sub(activation.issued_at_ms));
        // Expiry is judged against server-anchored time, not the
        // local wall clock: rolling the system time back cannot
        // extend a license, and past the offline grace (7 days, or
        // the code's own duration when shorter) the code must be
        // re-verified online. Basic features keep working either way.
        let anchor_age = self
            .server_anchor
            .map(|(_, at)| at.elapsed().as_millis() as u64);
        // A code whose grace clock has not started yet (just
        // typed in, not yet saved via set_activation_code) starts
        // it now: passing 0 would judge it against the last
        // heartbeat however old that is, refusing a fresh code
        // before it can be saved or heartbeated.
        let grace_start = if code_hash(code) == self.grace_code_hash {
            self.grace_start_ms
        } else {
            now
        };
        let effective_now = match license_time_verdict(
            now,
            self.last_server_time_ms,
            self.last_heartbeat_local_ms,
            anchor_age,
            grace_start,
            duration_ms,
        ) {
            Ok(effective) => effective,
            Err(LicenseTimeError::ClockAnomaly) => {
                return Err(t("系统时间异常（本地时间倒退），需要联网复验激活状态").to_owned());
            }
            Err(LicenseTimeError::GraceExpired) => {
                return Err(t("激活已超过离线宽限期未联网校验，联网后自动恢复高级功能").to_owned());
            }
        };
        if activation
            .expires_at_ms
            .is_some_and(|expires| effective_now >= expires)
        {
            return Err(t("激活码已过期").to_owned());
        }
        Ok(activation)
    }

    /// Records a same-machine renewal: `until_ms` becomes the
    /// effective expiry for `license_id` (old remaining time plus
    /// the new code's duration, computed by the host).
    pub fn set_renewal(&mut self, license_id: String, until_ms: u64) {
        self.renewed_license_id = license_id;
        self.renewed_until_ms = until_ms;
        *self.activation_cache.borrow_mut() = None;
        let mut state = self.client.state();
        state.renewed_license_id = self.renewed_license_id.clone();
        state.renewed_until_ms = self.renewed_until_ms;
        state.consumed_license_ids = self.consumed_license_ids.clone();
        let _ = self.client.save_state(&state);
    }

    /// Stable identity of an activation code for consumed
    /// tracking: its license id, or a hash of the code itself
    /// for legacy codes that carry no id.
    pub fn license_identity(activation: &Activation, code: &str) -> String {
        if activation.license_id.trim().is_empty() {
            format!("hash:{}", code_hash(code))
        } else {
            activation.license_id.clone()
        }
    }

    /// Whether this license identity was already consumed on
    /// this machine (its duration already counted once).
    pub fn activation_consumed(&self, identity: &str) -> bool {
        self.consumed_license_ids
            .iter()
            .any(|held| held == identity)
    }

    /// Records a license identity as consumed and persists it.
    pub fn mark_activation_consumed(&mut self, identity: String) {
        if !self.consumed_license_ids.contains(&identity) {
            self.consumed_license_ids.push(identity);
        }
        let mut state = self.client.state();
        state.consumed_license_ids = self.consumed_license_ids.clone();
        let _ = self.client.save_state(&state);
    }

    /// Host forwards the usage-statistics switch (settings,
    /// default on). Turning it off drops pending counts at once.
    pub fn set_usage_stats_enabled(&mut self, enabled: bool) {
        self.usage_stats_enabled = enabled;
        if !enabled && !self.pending_usage.is_empty() {
            self.pending_usage.clear();
            self.persist_license_state();
        }
    }

    pub fn usage_stats_enabled(&self) -> bool {
        self.usage_stats_enabled
    }

    /// Counts one feature use (feature registry id only, never
    /// content). Batched into the next heartbeat; a no-op while
    /// the privacy switch is off.
    pub fn record_feature_use(&mut self, feature: &str) {
        if !self.usage_stats_enabled
            || feature.is_empty()
            || !feature
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return;
        }
        *self.pending_usage.entry(feature.to_owned()).or_default() += 1;
    }

    /// A/B variant for a feature: Some(true) = B group,
    /// Some(false) = A group, None = no experiment on it.
    pub fn experiment_variant_b(&self, feature: &str) -> Option<bool> {
        self.experiment_variants
            .get(feature)
            .map(|variant| variant == "b")
    }

    /// Own feedback tickets with publisher status/reply, from
    /// the last heartbeat (empty until the first one lands).
    pub fn tickets(&self) -> &[TicketInfo] {
        &self.tickets
    }

    pub fn grant_expires_ms(&self) -> u64 {
        self.grant_expires_ms
    }

    /// Whether the server grant is live right now (server
    /// anchor + elapsed, offline grace applied).
    pub fn grant_active_now(&self) -> bool {
        self.grant_expires_ms > 0
            && self
                .entitlement_now()
                .is_ok_and(|now| now < self.grant_expires_ms)
    }

    /// Imports a signed blacklist export file's text. The first
    /// import pins the export public key; later imports signed
    /// by another key are refused. Returns entry count.
    pub fn import_blacklist_export(&mut self, text: &str) -> Result<usize, String> {
        let (entries, public_key, hash) = verify_blacklist_export(text).map_err(|_| {
            t("黑名单文件校验失败：不是发布者导出的签名名单，或文件已损坏").to_owned()
        })?;
        if !self.blacklist_public_key.is_empty() && self.blacklist_public_key != public_key {
            return Err(t("黑名单签名密钥与首次导入的不一致，已拒绝（防止伪造名单）").to_owned());
        }
        self.blacklist_public_key = public_key;
        self.blacklist_entries = entries;
        if !hash.is_empty() {
            self.blacklist_hash = hash;
        }
        if self.ban.is_none() {
            self.ban = blacklist_ban(&self.blacklist_entries, &self.device_code.clone(), now_ms());
        }
        self.persist_license_state();
        Ok(self.blacklist_entries.len())
    }

    /// Renewal reminder text when the current activation/grant
    /// expires within the publisher's remind window (once per
    /// expiry). `None` when not due or reminders are off.
    fn renewal_reminder_text(&mut self) -> Option<String> {
        if self.renewal_remind_days == 0 {
            return None;
        }
        let code_expiry = verify_activation_code(
            &self.activation_code,
            &self.client.activation_public_key(),
            &self.device_code,
            0,
        )
        .ok()
        .and_then(|activation| activation.expires_at_ms)
        .unwrap_or(0);
        let expiry = code_expiry.max(self.grant_expires_ms);
        if expiry == 0 || self.renewal_reminded_for_ms == expiry {
            return None;
        }
        // Server-anchored now (anchor + elapsed), never the
        // frozen last server time: offline, the reminder window
        // must keep approaching instead of standing still.
        let now = self
            .entitlement_now()
            .unwrap_or_else(|_| now_ms().max(self.last_server_time_ms));
        let window = self.renewal_remind_days * 86_400_000;
        if expiry <= now || expiry - now > window {
            return None;
        }
        self.renewal_reminded_for_ms = expiry;
        let days = (expiry - now).div_ceil(86_400_000);
        let mut text = tf(
            "激活还有 {days} 天到期，记得续费",
            &[("days", days.to_string())],
        );
        if !self.renewal_purchase_url.is_empty() {
            text += &tf("：{url}", &[("url", self.renewal_purchase_url.clone())]);
        }
        Some(text)
    }

    /// Whether this device currently holds a valid activation.
    /// Without one, only `eirvan_update::BASIC_FEATURES` run.
    /// A valid signed code, an account-bound license, an
    /// unexpired server trial, a server-side paid entitlement,
    /// an in-date open-API grant and the publisher's one-click
    /// activate-everyone switch all count, unioned — this is
    /// the one entitlement verdict the command dispatch layer
    /// asks, so no source can bypass the feature switches
    /// (they only lift the basic-only restriction, exactly
    /// like a code does), and turning the global switch off
    /// restores exactly the other sources' verdict.
    pub fn is_activated(&self, code: &str) -> bool {
        // Server anchor + elapsed, with the same rollback /
        // offline-grace rules as codes: judging against the
        // frozen last server time would keep a grant (or the
        // cached global switch) alive forever offline.
        let grant = self.grant_expires_ms > 0
            && self
                .entitlement_now()
                .is_ok_and(|now| now < self.grant_expires_ms);
        entitlement_union(
            !code.trim().is_empty() && self.verify_activation(code).is_ok(),
            self.account_entitled(),
            self.server_entitlement_active(),
            grant,
            self.global_activation_active_now(),
        )
    }

    /// Last server verdict of the one-click activate-everyone
    /// switch (settings shows it as 「已由管理员全员激活」).
    pub fn global_activation_enabled(&self) -> bool {
        self.global_activation_enabled
    }

    /// When the publisher last flipped the switch (server ms,
    /// 0 = never told).
    pub fn global_activation_updated_ms(&self) -> u64 {
        self.global_activation_updated_ms
    }

    /// Whether the global switch unlocks right now: cached
    /// verdict on and still inside the offline grace (past it,
    /// or with a rolled-back clock, it pauses until the next
    /// heartbeat re-confirms — see `global_activation_active`).
    pub fn global_activation_active_now(&self) -> bool {
        global_activation_active(self.global_activation_enabled, &self.entitlement_now())
    }

    /// Server-anchored effective now for entitlement expiry,
    /// same clock-rollback / offline-grace rules as activation
    /// codes: rolling the system clock back cannot extend a
    /// trial, and past the offline grace the entitlement pauses
    /// until the next successful heartbeat.
    fn entitlement_now(&self) -> Result<u64, LicenseTimeError> {
        let anchor_age = self
            .server_anchor
            .map(|(_, at)| at.elapsed().as_millis() as u64);
        license_time_verdict(
            now_ms(),
            self.last_server_time_ms,
            self.last_heartbeat_local_ms,
            anchor_age,
            // Only consulted before the first heartbeat lands:
            // the login/refresh that confirmed the account
            // entitlement starts its offline grace.
            self.account_entitlement_anchor_ms,
            None,
        )
    }

    /// Unexpired trial or paid entitlement from the server.
    pub fn server_entitlement_active(&self) -> bool {
        if !self.paid && self.trial_until_ms.is_none() && self.trial_days_left.is_none() {
            return false;
        }
        match self.entitlement_now() {
            Ok(now) => {
                paid_active(self.paid, self.trial_until_ms, self.trial_days_left, now)
                    || trial_active(self.trial_until_ms, self.trial_days_left, now)
            }
            Err(_) => false,
        }
    }

    /// Trial days left for display (`None` = server never
    /// reported a trial; 0 = expired). Recomputed from the
    /// expiry timestamp when there is one, so the offline
    /// countdown keeps moving; judged against server-anchored
    /// time when available.
    pub fn trial_days_left(&self) -> Option<i64> {
        let now = self
            .entitlement_now()
            .unwrap_or_else(|_| now_ms().max(self.last_server_time_ms));
        trial_days_left_display(self.trial_until_ms, self.trial_days_left, now)
    }

    pub fn trial_until_ms(&self) -> Option<u64> {
        self.trial_until_ms
    }

    pub fn paid(&self) -> bool {
        self.paid
    }

    /// Whether the paid entitlement is live right now (expiry
    /// and offline grace applied), for status display.
    pub fn paid_active_now(&self) -> bool {
        self.paid
            && self.entitlement_now().is_ok_and(|now| {
                paid_active(self.paid, self.trial_until_ms, self.trial_days_left, now)
            })
    }

    /// Publisher support contacts from the last heartbeat
    /// (empty fields are simply not shown).
    pub fn support(&self) -> &SupportInfo {
        &self.support
    }

    pub fn check(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let fetch = cx.background_spawn(async move { client.refresh() });
        cx.spawn(async move |this, cx| {
            let result = fetch.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(manifest) => {
                        this.manifest = manifest;
                        this.sync_push_endpoint();
                        // A fresher signed manifest may now carry
                        // this build's hash (or a just-installed
                        // update's): re-judge integrity against it.
                        this.check_integrity(cx);
                        this.status = this.restriction_status();
                        this.offer();
                        this.maybe_report(cx, false);
                        this.flush_feedback(cx);
                        this.flush_crash(cx);
                        // Important notices are shown without being asked for.
                        if this.unread().any(|level| level == Level::Important) {
                            this.set_open(true);
                        }
                    }
                    Err(error) => {
                        this.status =
                            tf("检查更新失败：{error}", &[("error", (error).to_string())]).into()
                    }
                }
                cx.notify();
            })
        })
        .detach();
    }

    /// Status line for publisher-imposed restrictions, so settings
    /// explains why no update is offered.
    fn restriction_status(&self) -> SharedString {
        if let Some(ban) = self.ban() {
            return if ban.note.is_empty() {
                t("这台设备已被封禁").into()
            } else {
                tf("这台设备已被封禁：{note}", &[("note", ban.note)]).into()
            };
        }
        if let Some(note) = self.account_ban() {
            return if note.is_empty() {
                t("这个账号已被封禁").into()
            } else {
                tf("这个账号已被封禁：{note}", &[("note", note.to_owned())]).into()
            };
        }
        if let Some(message) = self.region_block() {
            return message.to_owned().into();
        }
        if let Some(message) = self.force_update() {
            return message.to_owned().into();
        }
        if self.integrity_mismatch() {
            return t("软件文件校验不通过（疑似被篡改或损坏），请从官网重新下载安装").into();
        }
        if let Some(message) = self.version_disabled() {
            return if message.is_empty() {
                t("此版本已停用，请升级到最新版").into()
            } else {
                message.to_owned().into()
            };
        }
        if let Some(message) = self.server_maintenance().or_else(|| self.maintenance()) {
            return tf("维护模式：{message}", &[("message", message.to_owned())]).into();
        }
        if let Some(note) = self.blacklist_note() {
            return if note.is_empty() {
                t("这台设备已被限制更新，如有疑问请联系发布者").into()
            } else {
                tf("这台设备已被限制更新：{note}", &[("note", note.to_owned())]).into()
            };
        }
        if self.updates_paused() {
            return t("更新推送已暂停（发布者紧急停推中）").into();
        }
        if self.integrity_unofficial() {
            return t("非正式版（本地编译构建），文件校验不拦截").into();
        }
        "".into()
    }

    fn offer(&mut self) {
        // Gray release: outside the publisher's rollout bucket
        // no update is offered yet (forced upgrade still shows
        // its screen; raising the percentage admits more devices
        // by stable device-code hash).
        if !self.update_rollout_hit && self.force_update_message.is_empty() {
            if matches!(self.phase, Phase::Available(_)) {
                self.phase = Phase::Idle;
            }
            return;
        }
        if matches!(self.phase, Phase::Idle | Phase::Available(_)) {
            self.phase = match self.client.available(&self.manifest, &self.device_code) {
                Some(release) => Phase::Available(Box::new(release.clone())),
                None => Phase::Idle,
            };
        }
    }

    fn unread(&self) -> impl Iterator<Item = Level> + '_ {
        self.manifest
            .announcements_for_device(&self.client.version, now_ms(), &self.device_code)
            .into_iter()
            .filter(move |a| !self.read.contains(&a.id) && !self.deleted.contains(&a.id))
            .map(|a| a.level)
    }

    /// Announcements for this version that the user has not deleted,
    /// newest first.
    fn visible(&self) -> Vec<&Announcement> {
        self.manifest
            .announcements_for_device(&self.client.version, now_ms(), &self.device_code)
            .into_iter()
            .filter(|a| !self.deleted.contains(&a.id))
            .collect()
    }

    fn persist_announcement_state(&self) {
        let mut state = self.client.state();
        state.read_announcements = self.read.clone();
        state.deleted_announcements = self.deleted.clone();
        let _ = self.client.save_state(&state);
    }

    fn set_open(&mut self, open: bool) {
        if open {
            // Entrance leg, retargeting from the current pose when
            // interrupting an exit (panel_from/to still describe
            // it); a cold open starts hidden.
            let from = if self.open {
                current_visibility(
                    self.panel_from,
                    self.panel_to,
                    self.panel_started,
                    self.panel_duration_ms,
                )
            } else {
                0.
            };
            self.open = true;
            self.panel_closing = false;
            self.panel_gen += 1;
            self.panel_from = from;
            self.panel_to = 1.;
            self.panel_started = Some(std::time::Instant::now());
            let full = scaled_ms(PANEL_ENTER_MS, self.animation_mode);
            self.panel_duration_ms = ((full as f32 * (1. - from).max(0.15)) as u64).max(1);
        } else {
            self.open = false;
            self.panel_closing = false;
            self.panel_from = 0.;
            self.panel_to = 0.;
            self.panel_started = None;
        }
        if open {
            // Opening the list is "having seen them": everything
            // currently visible becomes read (badge clears), while
            // `just_read` keeps the newly-seen ones in the unread
            // section for this viewing. Read ids for announcements
            // outside this version's range are kept, not replaced.
            self.just_read = self
                .visible()
                .iter()
                .map(|a| a.id)
                .filter(|id| !self.read.contains(id))
                .collect();
            for id in &self.just_read {
                self.read.push(*id);
            }
            self.persist_announcement_state();
        } else {
            // Next open, this viewing's unread are history.
            self.just_read.clear();
            self.selected = None;
        }
    }

    /// Opens one announcement's detail; an announcement that arrived
    /// while the panel was open is marked read by viewing it, but
    /// stays in the unread section until the panel is closed.
    fn open_detail(&mut self, id: u64, cx: &mut Context<Self>) {
        self.selected = Some(id);
        self.detail_gen += 1;
        self.detail_dir = 1.;
        if !self.read.contains(&id) {
            self.read.push(id);
            if !self.just_read.contains(&id) {
                self.just_read.push(id);
            }
            self.persist_announcement_state();
        }
        cx.notify();
    }

    /// Deletes one history announcement locally. The × only exists
    /// on history rows (already read), so the unread count and the
    /// unread section are untouched.
    fn delete_history(&mut self, id: u64, cx: &mut Context<Self>) {
        if !self.deleted.contains(&id) {
            self.deleted.push(id);
            self.persist_announcement_state();
        }
        if self.selected == Some(id) {
            self.selected = None;
        }
        cx.notify();
    }

    /// Downloads and installs the available update. Hosts must gate this
    /// behind their command dispatch / feature switch.
    pub fn download(&mut self, cx: &mut Context<Self>) {
        if self.updates_paused() || self.blacklist_note().is_some() {
            self.phase = Phase::Idle;
            self.status = self.restriction_status();
            cx.notify();
            return;
        }
        if !matches!(self.phase, Phase::Available(_)) {
            return;
        }
        let downloaded = Arc::new(AtomicU64::new(0));
        let total = Arc::new(AtomicU64::new(0));
        let Phase::Available(release) = std::mem::replace(
            &mut self.phase,
            Phase::Downloading {
                downloaded: downloaded.clone(),
                total: total.clone(),
            },
        ) else {
            unreachable!("checked Available above");
        };
        let client = self.client.clone();
        let exe = self.exe.clone();
        let progress = {
            let downloaded = downloaded.clone();
            let total = total.clone();
            move |done: u64, size: u64| {
                downloaded.store(done, Ordering::Relaxed);
                total.store(size, Ordering::Relaxed);
            }
        };
        let install = cx.background_spawn(async move {
            client
                .install_with_progress(&release, &exe, &progress)
                .map_err(|e| (e.to_string(), release))
        });
        // Progress poll: the download thread only writes atomics,
        // so nudge observers (settings page / update popup) a few
        // times a second while the phase is Downloading. The loop
        // ends itself once the phase moves on.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                let still = this
                    .update(cx, |this, cx| {
                        let still = matches!(this.phase, Phase::Downloading { .. });
                        if still {
                            cx.notify();
                        }
                        still
                    })
                    .unwrap_or(false);
                if !still {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let result = install.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(()) => this.phase = Phase::Ready,
                    Err((error, release)) => {
                        this.phase = Phase::Available(release);
                        this.status =
                            tf("更新失败：{error}", &[("error", (error).to_string())]).into();
                    }
                }
                cx.notify();
            })
        })
        .detach();
        cx.notify();
    }

    /// Starts the new executable and quits.
    pub fn restart(&mut self, argument: Option<PathBuf>, cx: &mut Context<Self>) {
        let mut command = std::process::Command::new(&self.exe);
        command.args(argument);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            // CREATE_NO_WINDOW: a console-subsystem build must
            // not flash a console on restart.
            command.creation_flags(0x0800_0000);
        }
        match command.spawn() {
            Ok(_) => cx.quit(),
            Err(error) => {
                self.status = tf("重启失败：{error}", &[("error", (error).to_string())]).into();
                cx.notify();
            }
        }
    }

    /// Asks the host to save, then restart into the installed update.
    pub fn request_restart(&mut self, cx: &mut Context<Self>) {
        cx.emit(RestartRequested);
    }

    /// Announcement panel: one flat opaque popover colour (no
    /// gradient, never see-through), a light highlight edge,
    /// soft shadow and a large radius — the same surface
    /// language as the app's menus, expressed only with theme
    /// tokens so every theme restyles it.
    fn announcement_list(&self, cx: &App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let weak = self.weak.clone();
        let detail = self
            .selected
            .and_then(|id| self.visible().into_iter().find(|a| a.id == id));
        let content = match detail {
            Some(announcement) => self.announcement_detail(announcement, cx),
            None => self.announcement_sections(cx),
        };
        v_flex()
            .id("announcements")
            .mx_3()
            .my_2()
            .gap_3()
            .p_4()
            .rounded(px(14.))
            .border_1()
            // Highlight edge: a whisper of the foreground over the
            // translucent body, brighter than the plain border token.
            .border_color(theme.border.opacity(0.72))
            .shadow_lg()
            .overflow_hidden()
            // Opaque surface and occluded hit-testing: the panel floats
            // over the ribbon/content, and a translucent body let the
            // text underneath show through and garble both layers.
            .occlude()
            .text_color(theme.popover_foreground)
            .bg(theme.popover)
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(category_chip(&CategoryStyle {
                        color: theme.info,
                        icon: IconName::BellRing,
                    }))
                    .child(div().text_base().child(t("公告")))
                    .children(
                        (self.unread_count() > 0)
                            .then(|| category_pill(self.unread_count().to_string(), theme.danger)),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("announcements-close")
                            .px_2()
                            .py_0p5()
                            .rounded(px(8.))
                            .cursor_pointer()
                            .text_color(theme.muted_foreground)
                            .hover(|style| style.bg(theme.danger.opacity(0.14)))
                            .on_click(move |_, _, cx| {
                                let _ = weak.update(cx, |this, cx| {
                                    this.close_panel(cx);
                                });
                            })
                            .child("×"),
                    ),
            )
            .child(
                v_flex()
                    .id("announcements-scroll")
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .gap_2()
                    .child(self.detail_slide(content)),
            )
    }

    /// List ↔ detail slide: forward into a detail arrives from the
    /// right, back to the list from the left — mirror images on
    /// the same path, strong ease-out, fade riding along. Keyed by
    /// generation so rapid open/back interrupts cleanly instead of
    /// queueing. Reduced = fade with a whisper of travel; off =
    /// end state.
    fn detail_slide(&self, content: AnyElement) -> AnyElement {
        let mode = self.animation_mode;
        let dir = self.detail_dir;
        div()
            .with_animation(
                ("announcement-detail-slide", self.detail_gen as usize),
                Animation::new(Duration::from_millis(scaled_ms(DETAIL_SLIDE_MS, mode))),
                move |element, t| {
                    let eased = ease_out_strong(t);
                    let travel = match mode {
                        AnimationMode::Full => 24.,
                        AnimationMode::Reduced => 4.,
                        AnimationMode::Off => 0.,
                    };
                    element.ml(px(dir * (1. - eased) * travel)).opacity(
                        if mode == AnimationMode::Off {
                            1.
                        } else {
                            0.25 + 0.75 * eased
                        },
                    )
                },
            )
            .child(content)
            .into_any_element()
    }

    /// Unread (including this viewing's just-seen) on top, history
    /// below; either section is omitted when empty. Every section
    /// carries its own category colour (chip + pill + tinted card)
    /// — the mainstream colourful announcement centre, all solid
    /// theme colours, no gradients.
    fn announcement_sections(&self, cx: &App) -> AnyElement {
        let theme = cx.theme().clone();
        let visible = self.visible();
        let (unread, history): (Vec<_>, Vec<_>) = visible
            .into_iter()
            .partition(|a| !self.read.contains(&a.id) || self.just_read.contains(&a.id));
        if unread.is_empty()
            && history.is_empty()
            && self.server_announcements.is_empty()
            && self.feedback_replies.is_empty()
            && self.tickets.is_empty()
        {
            return v_flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_4()
                .child(category_chip(&CategoryStyle {
                    color: theme.chart_5,
                    icon: IconName::Inbox,
                }))
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(t("暂无公告")),
                )
                .into_any_element();
        }
        // One card shape for every category; only the colour and
        // chip glyph change. Solid tint + coloured hairline, no
        // gradient anywhere.
        let card = |color: Hsla| {
            h_flex()
                .items_start()
                .gap_2p5()
                .px_3()
                .py_2p5()
                .rounded(px(12.))
                .border_1()
                .border_color(color.opacity(0.32))
                .bg(color.opacity(0.06))
        };
        let mut sections = v_flex().gap_2();
        // Backend announcements + publisher feedback replies.
        if !self.server_announcements.is_empty() {
            let color = theme.info;
            sections = sections
                .child(section_header(
                    t("服务器公告"),
                    self.server_announcements.len(),
                    color,
                    cx,
                ))
                .children(self.server_announcements.iter().map(|a| {
                    let unread = !self.read_server_announcements.contains(&a.id);
                    card(color)
                        .child(category_chip(&CategoryStyle {
                            color,
                            icon: IconName::BellRing,
                        }))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_0p5()
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_1p5()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_base()
                                                .child(a.title.clone()),
                                        )
                                        .children(unread.then(|| {
                                            div()
                                                .flex_none()
                                                .size(px(8.))
                                                .rounded_full()
                                                .bg(theme.danger)
                                        })),
                                )
                                .when(!a.body.is_empty(), |this| {
                                    this.child(div().text_sm().child(a.body.clone()))
                                }),
                        )
                        .into_any_element()
                }));
        }
        if !self.feedback_replies.is_empty() {
            let color = theme.chart_2;
            sections = sections
                .child(section_header(
                    t("反馈回复"),
                    self.feedback_replies.len(),
                    color,
                    cx,
                ))
                .children(self.feedback_replies.iter().map(|reply| {
                    card(color)
                        .child(category_chip(&CategoryStyle {
                            color,
                            icon: IconName::MessageSquare,
                        }))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_0p5()
                                .when(!reply.body.is_empty(), |this| {
                                    this.child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(format!("{}：{}", t("你的反馈"), reply.body)),
                                    )
                                })
                                .child(div().text_sm().child(reply.reply.clone())),
                        )
                        .into_any_element()
                }));
        }
        // Own feedback tickets: publisher status + reply, so an
        // admin status change is visible without a reply text.
        // Status pill colour follows the state.
        if !self.tickets.is_empty() {
            let color = theme.chart_4;
            sections = sections
                .child(section_header(
                    t("我的反馈工单"),
                    self.tickets.len(),
                    color,
                    cx,
                ))
                .children(self.tickets.iter().map(|ticket| {
                    let (status, status_color) = match ticket.status.as_str() {
                        "doing" => (t("处理中"), theme.warning),
                        "resolved" => (t("已解决"), theme.success),
                        "closed" => (t("已关闭"), theme.muted_foreground),
                        _ => (t("待处理"), theme.info),
                    };
                    card(color)
                        .child(category_chip(&CategoryStyle {
                            color,
                            icon: IconName::ClipboardList,
                        }))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_0p5()
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_1p5()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_sm()
                                                .child(format!("#{}", ticket.id)),
                                        )
                                        .child(category_pill(status, status_color)),
                                )
                                .when(!ticket.body.is_empty(), |this| {
                                    this.child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(format!("{}：{}", t("你的反馈"), ticket.body)),
                                    )
                                })
                                .when(!ticket.reply.is_empty(), |this| {
                                    this.child(div().text_sm().child(ticket.reply.clone()))
                                }),
                        )
                        .into_any_element()
                }));
        }
        if !unread.is_empty() {
            sections = sections
                .child(section_header(
                    t("未读公告"),
                    unread.len(),
                    theme.chart_1,
                    cx,
                ))
                .children(unread.iter().map(|a| self.announcement_row(a, false, cx)));
        }
        if !history.is_empty() {
            sections = sections
                .child(section_header(
                    t("历史公告"),
                    history.len(),
                    theme.chart_5,
                    cx,
                ))
                .children(history.iter().map(|a| self.announcement_row(a, true, cx)));
        }
        sections.into_any_element()
    }

    fn announcement_row(&self, a: &Announcement, history: bool, cx: &App) -> AnyElement {
        let theme = cx.theme().clone();
        let important = a.level == Level::Important;
        // Category colour: important is always danger-red, unread
        // chart_1, history chart_5 — same mapping as the section
        // headers, so a row's colour says where it lives.
        let (color, icon) = if important {
            (theme.danger, IconName::Zap)
        } else if history {
            (theme.chart_5, IconName::ArchiveRestore)
        } else {
            (theme.chart_1, IconName::Sparkles)
        };
        let weak = self.weak.clone();
        let id = a.id;
        let mut row = h_flex()
            .id(("announcement", id))
            .w_full()
            .items_start()
            .gap_2p5()
            .px_3()
            .py_2p5()
            .rounded(px(12.))
            .border_1()
            .border_color(color.opacity(0.32))
            .bg(color.opacity(0.06))
            .cursor_pointer()
            .hover(|style| style.bg(color.opacity(0.12)))
            .on_click(move |_, _, cx| {
                let _ = weak.update(cx, |this, cx| this.open_detail(id, cx));
            })
            .child(category_chip(&CategoryStyle { color, icon }))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .child(div().flex_1().min_w_0().text_base().child(a.title.clone()))
                            .children(important.then(|| category_pill(t("重要"), theme.danger))),
                    )
                    .children(a.link().map(|(name, _)| {
                        div()
                            .text_sm()
                            .text_color(theme.link)
                            .child(name.to_owned())
                    })),
            );
        if history {
            // Delete-this-history-row ×, on the right; it must not
            // also open the detail.
            let weak = self.weak.clone();
            row = row.child(
                div()
                    .id(("announcement-delete", id))
                    .px_2()
                    .py_0p5()
                    .rounded(px(8.))
                    .cursor_pointer()
                    .text_color(theme.muted_foreground)
                    .hover(|style| style.bg(theme.danger.opacity(0.14)))
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        let _ = weak.update(cx, |this, cx| this.delete_history(id, cx));
                    })
                    .child("×"),
            );
        } else {
            row = row.child(
                div()
                    .mt_1p5()
                    .flex_none()
                    .size(px(8.))
                    .rounded_full()
                    .bg(theme.danger),
            );
        }
        row.into_any_element()
    }

    /// One announcement: coloured chip + title, Markdown body (its
    /// links open in the system browser), and the call-to-action
    /// link name, which opens its URL the same way. Only
    /// http/https ever opens. Arrives/leaves via `detail_slide`.
    fn announcement_detail(&self, a: &Announcement, cx: &App) -> AnyElement {
        let theme = cx.theme().clone();
        let important = a.level == Level::Important;
        let (color, icon) = if important {
            (theme.danger, IconName::Zap)
        } else {
            (theme.chart_1, IconName::Sparkles)
        };
        let weak = self.weak.clone();
        v_flex()
            .gap_2()
            .px_1()
            .child(
                div()
                    .id("announcement-back")
                    .px_2()
                    .py_0p5()
                    .rounded(px(8.))
                    .cursor_pointer()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .hover(|style| style.bg(color.opacity(0.12)))
                    .on_click(move |_, _, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.selected = None;
                            this.detail_gen += 1;
                            this.detail_dir = -1.;
                            cx.notify();
                        });
                    })
                    .child(format!("‹ {}", t("返回"))),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_2p5()
                    .child(category_chip(&CategoryStyle { color, icon }))
                    .child(div().flex_1().min_w_0().text_lg().child(a.title.clone()))
                    .children(important.then(|| category_pill(t("重要"), theme.danger))),
            )
            .child(
                TextView::markdown(("notice", a.id), a.body.clone()).on_link_click(
                    |url, _, _, cx| {
                        // TextView would open any scheme via
                        // App::open_url by default; announcement
                        // bodies only ever open web links.
                        if valid_link_url(url) {
                            cx.open_url(url);
                        }
                    },
                ),
            )
            .children(a.link().map(|(name, url)| {
                let url = url.to_owned();
                div()
                    .id(("announcement-link", a.id))
                    .px_1()
                    .py_0p5()
                    .rounded(px(8.))
                    .cursor_pointer()
                    .text_base()
                    .text_color(theme.link)
                    .underline()
                    .hover(|style| style.text_color(theme.link_hover))
                    .on_click(move |_, _, cx| {
                        if valid_link_url(&url) {
                            cx.open_url(&url);
                        }
                    })
                    .child(name.to_owned())
            }))
            .into_any_element()
    }
}

impl Render for UpdateCenter {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The announcement entry point lives in the host's menu bar;
        // this bar only carries update status.
        let mut bar = h_flex()
            .gap_2()
            .p_1()
            .text_sm()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("check")
                    .label(t("检查更新"))
                    .on_click(cx.listener(|this, _, _, cx| this.check(cx))),
            )
            .child(format!("v{}", self.client.version));
        bar = match &self.phase {
            Phase::Idle => bar,
            Phase::Available(release) => bar
                .child(tf(
                    "新版本 v{}：{}",
                    &[
                        ("", (release.version).to_string()),
                        ("", (release.notes).to_string()),
                    ],
                ))
                .child(
                    Button::new("update")
                        .label(t("立即更新"))
                        .on_click(cx.listener(|this, _, _, cx| this.download(cx))),
                ),
            Phase::Downloading { downloaded, total } => {
                let (downloaded, total) = (
                    downloaded.load(Ordering::Relaxed),
                    total.load(Ordering::Relaxed),
                );
                bar.child(match (downloaded * 100).checked_div(total) {
                    Some(percent) => tf(
                        "正在下载更新… {percent}%",
                        &[("percent", percent.to_string())],
                    ),
                    None => t("正在下载更新…").to_owned(),
                })
            }
            Phase::Ready => bar.child(t("更新已安装，重启后生效")).child(
                Button::new("restart")
                    .label(t("立即重启"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(RestartRequested))),
            ),
        };
        v_flex()
            .child(bar.child(self.status.clone()))
            .children(self.announcement_panel(cx))
    }
}

#[cfg(test)]
mod announcement_motion_tests {
    use super::*;

    #[test]
    fn entrance_and_exit_are_mirror_legs_on_one_path() {
        // Entrance 0 -> 1 and exit 1 -> 0 pass through the same
        // poses in reverse: at progress t the exit sits where the
        // entrance sat at 1 - t in visibility terms of the eased
        // curve, and the offset always points up toward the bell.
        for t in [0., 0.25, 0.5, 0.75, 1.] {
            let entering = panel_visibility(0., 1., t);
            let exiting = panel_visibility(1., 0., t);
            assert!((entering + exiting - 1.).abs() < 1e-6);
            let (dy, opacity) = panel_pose(entering, AnimationMode::Full);
            assert!(dy <= 0., "hidden pose is up toward the bell");
            assert!((0. ..=1.).contains(&opacity));
        }
        assert_eq!(panel_pose(1., AnimationMode::Full), (0., 1.));
        assert_eq!(panel_pose(0., AnimationMode::Off), (0., 1.));
    }

    #[test]
    fn interrupting_retargets_from_the_current_pose() {
        // Half-way through an entrance, closing starts from the
        // current visibility, not from fully open.
        let started = std::time::Instant::now() - Duration::from_millis(110);
        let current = current_visibility(0., 1., Some(started), 220);
        assert!(current > 0.5 && current < 1.);
        // The exit leg then starts exactly there (no jump).
        assert_eq!(panel_visibility(current, 0., 0.), current);
        // Settled / never started legs report their target.
        assert_eq!(current_visibility(0., 1., None, 220), 1.);
        assert_eq!(
            current_visibility(1., 0., Some(std::time::Instant::now()), 1),
            0.
        );
    }

    #[test]
    fn durations_scale_with_mode_and_exits_are_faster() {
        const { assert!(PANEL_EXIT_MS < PANEL_ENTER_MS) };
        assert_eq!(scaled_ms(PANEL_ENTER_MS, AnimationMode::Full), 380);
        assert!(scaled_ms(PANEL_ENTER_MS, AnimationMode::Reduced) < 380);
        assert_eq!(scaled_ms(PANEL_ENTER_MS, AnimationMode::Off), 1);
    }
}
