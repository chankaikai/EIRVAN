//! Realtime push channel: one long-lived WebSocket to the
//! backend (`GET {endpoint}/ws?device=<device_code>`, Durable
//! Object + hibernation server-side) so bans, unbans, license
//! revocations, heartbeat-interval changes and update notices
//! land within a second instead of at the next heartbeat. That
//! is what lets the publisher stretch the heartbeat interval
//! (saving server quota) without slowing enforcement.
//!
//! Push is an accelerator, never the only path: the heartbeat
//! still runs and re-checks everything, and every (re)connect
//! emits [`PushEvent::Connected`] so the host immediately
//! re-heartbeats and resyncs anything pushed while offline.

use std::io::ErrorKind;
use std::sync::mpsc::Sender;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Error as WsError, Message};

use crate::client::valid_heartbeat_interval_sec;

/// One server push, already validated. Unknown types and
/// malformed payloads never become events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushEvent {
    /// Socket (re)connected: resync via one heartbeat now.
    Connected,
    Banned {
        note: String,
        until_ms: Option<u64>,
    },
    Unbanned,
    LicenseRevoked {
        license_id: String,
    },
    LicenseRestored {
        license_id: String,
    },
    HeartbeatInterval(u64),
    UpdateAvailable {
        message: String,
    },
    /// Region service policy changed: re-heartbeat now so the
    /// region verdict (which depends on this device's IP) is
    /// re-judged immediately instead of at the next interval.
    RegionPolicyChanged,
    /// The logged-in account was banned/unbanned by the
    /// publisher (pushed to every device bound to it).
    AccountBanned {
        note: String,
    },
    AccountUnbanned,
    /// New server announcement: show it (popup or banner per
    /// `popup`) and re-heartbeat to sync the full list.
    Announcement {
        id: u64,
        title: String,
        body: String,
        popup: bool,
    },
    /// Publisher replied to this device's feedback.
    FeedbackReply {
        id: u64,
        reply: String,
    },
    /// Server-side config changed (`key` names what: trial,
    /// support, feature overrides, …). The push carries no new
    /// values — the host re-heartbeats immediately and the
    /// heartbeat answer is the single source of truth, exactly
    /// like `RegionPolicyChanged`.
    ConfigChanged {
        key: String,
    },
    /// Feedback ticket status/reply changed: re-heartbeat to
    /// pull the new progress.
    TicketUpdate,
    /// Server-side grant (open-API开通) changed: re-heartbeat
    /// to pick up the new expiry.
    GrantUpdated,
    /// Experiment set changed: re-heartbeat for new assignments.
    ExperimentsChanged,
    /// Renewal reminder config changed: re-heartbeat.
    RenewalConfigChanged,
    /// Publisher pushed a renewal reminder to everyone.
    RenewalReminder {
        message: String,
    },
    /// Server maintenance mode toggled: re-heartbeat now so the
    /// maintenance verdict/message lands immediately.
    MaintenanceChanged,
    /// A build was disabled/enabled server-side: re-heartbeat
    /// now so the forced-upgrade verdict lands immediately.
    VersionDisabledChanged,
    /// The publisher flipped the one-click activate-everyone
    /// switch. `enabled` carries the new verdict so the host
    /// applies it immediately (and still re-heartbeats to
    /// confirm + re-anchor server time); `None` = the frame
    /// carried no readable verdict, re-heartbeat only.
    GlobalActivationChanged {
        enabled: Option<bool>,
        updated_ms: u64,
    },
}

/// Parses one push frame. `None` for keepalive replies, unknown
/// types and anything malformed — a bad frame must never change
/// license state.
pub fn parse_push_message(text: &str) -> Option<PushEvent> {
    if text == "pong" {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let field = |key: &str| value.get(key).and_then(|v| v.as_str()).unwrap_or("");
    match value.get("type")?.as_str()? {
        "banned" => Some(PushEvent::Banned {
            note: field("note").chars().take(200).collect(),
            until_ms: value
                .get("ban_until_ms")
                .and_then(|v| v.as_u64())
                .filter(|until| *until > 0),
        }),
        "unbanned" => Some(PushEvent::Unbanned),
        "license_revoked" => {
            let license_id = field("license_id");
            (!license_id.is_empty()).then(|| PushEvent::LicenseRevoked {
                license_id: license_id.to_owned(),
            })
        }
        "license_restored" => {
            let license_id = field("license_id");
            (!license_id.is_empty()).then(|| PushEvent::LicenseRestored {
                license_id: license_id.to_owned(),
            })
        }
        "heartbeat_interval" => value
            .get("heartbeat_interval_sec")
            .and_then(|v| v.as_u64())
            .and_then(valid_heartbeat_interval_sec)
            .map(PushEvent::HeartbeatInterval),
        "update_available" => Some(PushEvent::UpdateAvailable {
            message: field("message").chars().take(200).collect(),
        }),
        "region_policy" => Some(PushEvent::RegionPolicyChanged),
        "account_banned" => Some(PushEvent::AccountBanned {
            note: value
                .get("note")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        }),
        "account_unbanned" => Some(PushEvent::AccountUnbanned),
        "announcement" => {
            let id = value.get("id").and_then(|v| v.as_u64()).unwrap_or(0);
            let title: String = field("title").chars().take(120).collect();
            (!title.is_empty()).then(|| PushEvent::Announcement {
                id,
                title,
                body: field("body").chars().take(4000).collect(),
                popup: value.get("popup").and_then(|v| v.as_bool()).unwrap_or(true),
            })
        }
        "feedback_reply" => {
            let id = value.get("id").and_then(|v| v.as_u64()).unwrap_or(0);
            let reply: String = field("reply").chars().take(2000).collect();
            (!reply.is_empty()).then_some(PushEvent::FeedbackReply { id, reply })
        }
        // Even a missing/empty key still means "something
        // changed": re-heartbeating is always safe, ignoring a
        // real change is not.
        "config_changed" => Some(PushEvent::ConfigChanged {
            key: field("key").chars().take(100).collect(),
        }),
        "ticket_update" => Some(PushEvent::TicketUpdate),
        "grant_updated" => Some(PushEvent::GrantUpdated),
        "experiments_changed" => Some(PushEvent::ExperimentsChanged),
        "renewal_config" => Some(PushEvent::RenewalConfigChanged),
        "renewal_reminder" => Some(PushEvent::RenewalReminder {
            message: field("message").chars().take(200).collect(),
        }),
        "global_activation" => Some(PushEvent::GlobalActivationChanged {
            enabled: value.get("enabled").and_then(|v| v.as_bool()),
            updated_ms: value
                .get("updated_ms")
                .and_then(|v| v.as_u64())
                .unwrap_or(0),
        }),
        "maintenance" => Some(PushEvent::MaintenanceChanged),
        "version_disabled" => Some(PushEvent::VersionDisabledChanged),
        _ => None,
    }
}

/// `https://host/base` -> `wss://host/base/ws?device=CODE`;
/// plain `ws://` only for localhost endpoints (same rule as
/// [`crate::endpoint_ok`]). Device codes are `[A-Z0-9-]`, safe
/// in a query value as-is.
pub fn push_url(endpoint: &str, device_code: &str) -> Option<String> {
    let endpoint = endpoint.trim().trim_end_matches('/');
    let base = if let Some(rest) = endpoint.strip_prefix("https://") {
        format!("wss://{rest}")
    } else {
        let rest = endpoint.strip_prefix("http://")?;
        let host = rest.split('/').next().unwrap_or("");
        let host = host.rsplit('@').next().unwrap_or(host);
        let host = host.split(':').next().unwrap_or(host);
        if host != "localhost" && host != "127.0.0.1" {
            return None;
        }
        format!("ws://{rest}")
    };
    Some(format!("{base}/ws?device={device_code}"))
}

/// Reconnect backoff: 2s doubling to a 5-minute cap, ±25%
/// jitter so a server restart does not get every client back in
/// the same second. A connection that lived at least a minute
/// resets the ladder.
fn backoff(failures: u32, jitter_seed: u64) -> Duration {
    let base = (2u64 << failures.min(8)).min(300);
    let spread = base / 4;
    let offset = if spread == 0 {
        0
    } else {
        jitter_seed % (2 * spread + 1)
    };
    Duration::from_secs(base - spread + offset)
}

fn jitter_seed() -> u64 {
    let mut bytes = [0u8; 8];
    if getrandom::fill(&mut bytes).is_ok() {
        u64::from_le_bytes(bytes)
    } else {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64)
    }
}

/// How often the keepalive text ping goes out. The server
/// runtime answers "pong" itself (hibernation auto-response),
/// so this never wakes the Durable Object.
const PING_EVERY: Duration = Duration::from_secs(90);
/// No frame at all (not even a pong) for this long = dead
/// connection (NAT drop, sleep/wake): reconnect.
const DEAD_AFTER: Duration = Duration::from_secs(240);
/// Socket read slice; also how often endpoint changes and
/// liveness are re-checked.
const READ_SLICE: Duration = Duration::from_secs(20);

/// Blocking push loop; run it on its own thread. `endpoint` is
/// shared so the host can retarget (or disable, `None`) the
/// channel when settings change: a changed endpoint drops the
/// current socket and reconnects to the new one. Returns when
/// the receiver is gone (app shutting down).
pub fn run_push_loop(
    endpoint: Arc<RwLock<Option<String>>>,
    device_code: String,
    events: Sender<PushEvent>,
) {
    let mut failures: u32 = 0;
    loop {
        let current = endpoint.read().ok().and_then(|guard| guard.clone());
        let Some(url) = current
            .as_deref()
            .and_then(|endpoint| push_url(endpoint, &device_code))
        else {
            // Push disabled / endpoint unusable: idle, re-check
            // when settings may have changed. Heartbeat still
            // carries every verdict meanwhile.
            std::thread::sleep(Duration::from_secs(30));
            continue;
        };
        let connected_at = Instant::now();
        match connect_and_pump(&url, &endpoint, current.as_deref(), &events) {
            PumpEnd::ReceiverGone => return,
            PumpEnd::Dropped => {
                if connected_at.elapsed() >= Duration::from_secs(60) {
                    failures = 0;
                }
                std::thread::sleep(backoff(failures, jitter_seed()));
                failures = failures.saturating_add(1);
            }
        }
    }
}

enum PumpEnd {
    Dropped,
    ReceiverGone,
}

fn connect_and_pump(
    url: &str,
    endpoint: &Arc<RwLock<Option<String>>>,
    connected_endpoint: Option<&str>,
    events: &Sender<PushEvent>,
) -> PumpEnd {
    let Ok((mut socket, _response)) = tungstenite::connect(url) else {
        return PumpEnd::Dropped;
    };
    // Bounded reads so liveness, ping schedule and endpoint
    // changes are re-checked even on a silent socket.
    match socket.get_mut() {
        MaybeTlsStream::Plain(stream) => {
            let _ = stream.set_read_timeout(Some(READ_SLICE));
        }
        MaybeTlsStream::Rustls(stream) => {
            let _ = stream.sock.set_read_timeout(Some(READ_SLICE));
        }
        _ => {}
    }
    if events.send(PushEvent::Connected).is_err() {
        return PumpEnd::ReceiverGone;
    }
    let mut last_rx = Instant::now();
    let mut last_ping = Instant::now();
    loop {
        match socket.read() {
            Ok(Message::Text(text)) => {
                last_rx = Instant::now();
                if let Some(event) = parse_push_message(&text)
                    && events.send(event).is_err()
                {
                    return PumpEnd::ReceiverGone;
                }
            }
            Ok(Message::Ping(_)) | Ok(Message::Pong(_)) => {
                last_rx = Instant::now();
                // Flush the queued pong reply.
                let _ = socket.flush();
            }
            Ok(Message::Close(_)) => return PumpEnd::Dropped,
            Ok(_) => {
                last_rx = Instant::now();
            }
            Err(WsError::Io(error))
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                // Read slice elapsed with no frame: fall through
                // to the liveness checks below.
            }
            Err(_) => return PumpEnd::Dropped,
        }
        // Settings retargeted the server: reconnect there.
        let current = endpoint.read().ok().and_then(|guard| guard.clone());
        if current.as_deref() != connected_endpoint {
            let _ = socket.close(None);
            return PumpEnd::Dropped;
        }
        if last_rx.elapsed() > DEAD_AFTER {
            return PumpEnd::Dropped;
        }
        if last_ping.elapsed() >= PING_EVERY {
            last_ping = Instant::now();
            if socket.send(Message::text("ping")).is_err() {
                return PumpEnd::Dropped;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_push_type() {
        assert_eq!(
            parse_push_message(
                r#"{"type":"banned","note":"abuse","ban_until_ms":123,"server_time_ms":9}"#
            ),
            Some(PushEvent::Banned {
                note: "abuse".into(),
                until_ms: Some(123)
            })
        );
        assert_eq!(
            parse_push_message(r#"{"type":"banned","note":"","ban_until_ms":null}"#),
            Some(PushEvent::Banned {
                note: String::new(),
                until_ms: None
            })
        );
        assert!(matches!(
            parse_push_message(
                r#"{"type":"announcement","id":3,"title":"维护","body":"今晚","popup":true}"#
            ),
            Some(PushEvent::Announcement {
                id: 3,
                popup: true,
                ..
            })
        ));
        assert!(matches!(
            parse_push_message(r#"{"type":"feedback_reply","id":9,"reply":"已修"}"#),
            Some(PushEvent::FeedbackReply { id: 9, .. })
        ));
        assert_eq!(
            parse_push_message(r#"{"type":"config_changed"}"#),
            Some(PushEvent::ConfigChanged { key: String::new() })
        );
        assert_eq!(
            parse_push_message(r#"{"type":"unbanned"}"#),
            Some(PushEvent::Unbanned)
        );
        assert_eq!(
            parse_push_message(r#"{"type":"license_revoked","license_id":"L-1"}"#),
            Some(PushEvent::LicenseRevoked {
                license_id: "L-1".into()
            })
        );
        assert_eq!(
            parse_push_message(r#"{"type":"license_restored","license_id":"L-1"}"#),
            Some(PushEvent::LicenseRestored {
                license_id: "L-1".into()
            })
        );
        assert_eq!(
            parse_push_message(r#"{"type":"heartbeat_interval","heartbeat_interval_sec":900}"#),
            Some(PushEvent::HeartbeatInterval(900))
        );
        assert_eq!(
            parse_push_message(r#"{"type":"update_available","message":"v0.2"}"#),
            Some(PushEvent::UpdateAvailable {
                message: "v0.2".into()
            })
        );
        assert_eq!(
            parse_push_message(r#"{"type":"config_changed","key":"support"}"#),
            Some(PushEvent::ConfigChanged {
                key: "support".into()
            })
        );
        // Missing key still triggers the re-heartbeat resync.
        assert_eq!(
            parse_push_message(r#"{"type":"config_changed"}"#),
            Some(PushEvent::ConfigChanged { key: String::new() })
        );
        assert_eq!(
            parse_push_message(
                r#"{"type":"global_activation","enabled":true,"updated_ms":42}"#
            ),
            Some(PushEvent::GlobalActivationChanged {
                enabled: Some(true),
                updated_ms: 42,
            })
        );
        assert_eq!(
            parse_push_message(r#"{"type":"global_activation","enabled":false}"#),
            Some(PushEvent::GlobalActivationChanged {
                enabled: Some(false),
                updated_ms: 0,
            })
        );
        // Unreadable verdict: still an event (re-heartbeat to
        // learn the truth), never a guessed on/off.
        assert_eq!(
            parse_push_message(r#"{"type":"global_activation","enabled":"yes"}"#),
            Some(PushEvent::GlobalActivationChanged {
                enabled: None,
                updated_ms: 0,
            })
        );
    }

    #[test]
    fn rejects_keepalive_unknown_and_malformed() {
        assert_eq!(
            parse_push_message(r#"{"type":"maintenance"}"#),
            Some(PushEvent::MaintenanceChanged)
        );
        assert_eq!(
            parse_push_message(r#"{"type":"version_disabled"}"#),
            Some(PushEvent::VersionDisabledChanged)
        );
        assert_eq!(parse_push_message("pong"), None);
        assert_eq!(parse_push_message("not json"), None);
        assert_eq!(parse_push_message(r#"{"type":"something_else"}"#), None);
        assert_eq!(parse_push_message(r#"{"note":"no type"}"#), None);
        // Revocation without an id, and out-of-range intervals,
        // must never change state.
        assert_eq!(parse_push_message(r#"{"type":"license_revoked"}"#), None);
        assert_eq!(
            parse_push_message(r#"{"type":"heartbeat_interval","heartbeat_interval_sec":5}"#),
            None
        );
        assert_eq!(
            parse_push_message(r#"{"type":"heartbeat_interval","heartbeat_interval_sec":99999}"#),
            None
        );
    }

    #[test]
    fn push_url_schemes() {
        assert_eq!(
            push_url("https://eirvan-api.example.workers.dev", "E-ABC123").as_deref(),
            Some("wss://eirvan-api.example.workers.dev/ws?device=E-ABC123")
        );
        assert_eq!(
            push_url("https://example.com/base/", "E-1").as_deref(),
            Some("wss://example.com/base/ws?device=E-1")
        );
        assert_eq!(
            push_url("http://localhost:8787", "E-1").as_deref(),
            Some("ws://localhost:8787/ws?device=E-1")
        );
        assert_eq!(push_url("http://example.com", "E-1"), None);
        assert_eq!(push_url("example.com", "E-1"), None);
        assert_eq!(push_url("", "E-1"), None);
    }

    #[test]
    fn backoff_doubles_caps_and_jitters() {
        assert!((1..=3).contains(&backoff(0, 0).as_secs()));
        assert!((3..=5).contains(&backoff(1, 7).as_secs()));
        assert!((225..=375).contains(&backoff(20, 12345).as_secs()));
        // Jitter actually spreads retries.
        let values: std::collections::HashSet<u64> =
            (0..50).map(|seed| backoff(3, seed).as_secs()).collect();
        assert!(values.len() > 1);
    }
}
