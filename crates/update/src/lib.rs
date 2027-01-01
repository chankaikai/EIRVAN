//! Serverless updates: a signed manifest kept in the repository and mirrored
//! by Gitee and GitHub. Covers releases, staged rollout, feature switches and
//! announcements. Verification only — signing/issuance lives in the private
//! publisher repository. See `docs/update-system.md`.

mod account;
mod activation;
mod client;
mod install;
mod manifest;
mod push;
mod service;

pub use account::{
    AccountDevice, AccountError, AccountInfo, AuthOutcome, ForeignLogin, LoginHistoryEntry,
    LoginPlace, account_bind_license, account_change_password,
    account_change_password_with_options, account_login, account_login_history,
    account_login_with_captcha, account_logout, account_me, account_register,
    account_register_with_captcha, account_reset_password, account_unbind_device,
    account_update_profile, avatar_initial,
};
pub use activation::{ACTIVATION_PRODUCT, Activation, ActivationError, verify_activation_code};
pub use client::{
    BanInfo, BlacklistShareEntry, Client, ClientError, CrashReport, EntryVisibility,
    ExperimentAssignment, Feedback, FeedbackReply, HEARTBEAT_INTERVAL_DEFAULT_SEC,
    HEARTBEAT_INTERVAL_MAX_SEC, HEARTBEAT_INTERVAL_MIN_SEC, Heartbeat, IntegrityStatus,
    InviteOutcome, LICENSE_OFFLINE_GRACE_MS, LicenseStatus, LicenseTimeError, RedeemOutcome,
    ServerAnnouncement, State, SupportInfo, TicketInfo, blacklist_ban, blacklist_device_hash,
    endpoint_ok, entitlement_union, experiment_allows, feature_override_allows, fetch_tickets,
    format_unix_ms, global_activation_active, heartbeat_response_valid, http_get,
    license_time_verdict, local_timezone, local_tz_offset_min, merge_server_announcements,
    os_description, paid_active, post_crash, post_feedback, post_feedback_reply_read,
    post_heartbeat, post_heartbeat_as, post_invite_claim, post_redeem, post_report, server_proxy,
    trial_active, trial_days_left_display, valid_heartbeat_interval_sec, verify_blacklist_export,
    verify_integrity,
};
pub use install::{StartupAction, apply_binary, restore_previous};
pub use manifest::{
    Announcement, Artifact, BASIC_FEATURES, BlacklistEntry, Channel, ConfigEntry,
    DeviceFeatureRule, FEATURES, FeatureRule, KeyRotation, Level, Maintenance, Manifest,
    ManifestError, Patch, Product, Release, SCHEMA, ServerConfig, VerifiedManifest, bucket,
    is_basic_feature, normalize_device_code, valid_link_url, verify, verify_trusted,
};
pub use push::{PushEvent, parse_push_message, push_url, run_push_loop};
pub use service::{
    Captcha, CaptchaAnswer, DIAGNOSTICS_LOG_LIMIT, DeleteAccountOutcome, Faq, FeedbackOutcome,
    STORE_PAYLOAD_LIMIT, StoreItem, base64_decode, base64_encode, cancel_delete_account,
    delete_account, fetch_captcha, fetch_faq, fetch_store_items, post_feedback_outcome,
    sanitize_diagnostics_log, submit_store_item, truncate_log_tail, upload_diagnostics,
};

/// Order matters: the domestic mirror is tried first.
pub const CHANNEL_URLS: [&str; 2] = [
    "https://gitee.com/lu-chen-0213/eirvan/raw/main/release/channel.json",
    "https://raw.githubusercontent.com/chankaikai/EIRVAN/main/release/channel.json",
];

pub const DOWNLOAD_BASES: [&str; 2] = [
    "https://gitee.com/lu-chen-0213/eirvan/releases/download",
    "https://github.com/chankaikai/EIRVAN/releases/download",
];

/// Hex Ed25519 public key, compiled in. Empty until the owner generates one;
/// while empty, nothing online is trusted.
pub const PUBLIC_KEY: &str = include_str!("../../../release/public_key.txt");

/// Hex Ed25519 recovery public key, compiled in alongside `PUBLIC_KEY`.
/// It can only authorize replacing the main key (see `verify_trusted`);
/// it cannot sign ordinary manifests. Empty until the owner generates
/// the key pair; while either key is empty, nothing online is trusted.
pub const RECOVERY_PUBLIC_KEY: &str = include_str!("../../../release/recovery_public_key.txt");
