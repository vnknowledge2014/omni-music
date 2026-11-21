//! Cross-device playback state, in the spirit of Spotify Connect.
//!
//! One client at a time is the **active device** — the one actually producing
//! sound. It publishes a snapshot of what it is playing; every other client
//! mirrors that snapshot and shows a "playing on <device>" state instead of
//! starting its own audio.
//!
//! Non-active clients can still drive playback by sending a remote command,
//! which is broadcast and executed by the active device.
//!
//! Snapshots live in memory only: they describe *right now*, and a stale
//! snapshot from a previous run would be worse than none.

use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tauri::AppHandle;

/// How long a snapshot stays authoritative without a refresh. A device that
/// disappears (closed tab, sleep) must not hold the session hostage.
pub const STALE_AFTER_SECONDS: i64 = 30;
pub const PAUSED_TTL_SECONDS: i64 = 24 * 60 * 60;

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct PlaybackSnapshot {
    pub device_id: String,
    #[serde(default)]
    pub device_name: String,
    /// The track object as the frontend models it; opaque to Rust.
    #[serde(default)]
    pub track: Option<serde_json::Value>,
    #[serde(default)]
    pub position_seconds: f64,
    #[serde(default)]
    pub duration_seconds: f64,
    #[serde(default)]
    pub is_playing: bool,
    #[serde(default)]
    pub volume: f64,
    #[serde(default)]
    pub shuffle: bool,
    #[serde(default)]
    pub repeat_mode: String,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub updated_at_ms: i64,
    /// The tracks queued after the current one, as the frontend models them.
    ///
    /// `None` means "unchanged" rather than "empty": the active device only
    /// resends the queue when it actually changes, so the once-a-second
    /// position updates stay small. Without it a device taking playback over
    /// continued with its *own* queue and the two devices drifted onto
    /// different songs from the next track onwards.
    #[serde(default)]
    pub queue: Option<Vec<serde_json::Value>>,
}

#[derive(Default)]
pub struct PlaybackSyncState {
    pub snapshot: Mutex<Option<PlaybackSnapshot>>,
    /// Retained across >30s idle pauses so `queue_manage(show)` and CLI `queue show`
    /// still return the paused queue even after 1Hz position updates stop.
    pub last_known_queue: Mutex<Option<Vec<serde_json::Value>>>,
}

/// A snapshot older than [`STALE_AFTER_SECONDS`] no longer counts as active.
pub fn is_stale(snapshot: &PlaybackSnapshot, now_secs: i64) -> bool {
    now_secs - snapshot.updated_at > STALE_AFTER_SECONDS
}

/// Keep the queue the active device published earlier when this update omits it.
///
/// Only carries forward within the same device: a different device taking over
/// brings its own session, and inheriting a stranger's queue would be worse
/// than having none.
pub fn carry_queue_forward(current: Option<&PlaybackSnapshot>, incoming: &mut PlaybackSnapshot) {
    if incoming.queue.is_some() {
        return;
    }
    if let Some(cur) = current {
        if cur.device_id == incoming.device_id {
            incoming.queue = cur.queue.clone();
        }
    }
}

/// Whether `incoming` is allowed to replace `current`.
///
/// The session belongs to whoever is making sound. A device that is *not*
/// playing must never overwrite a different device's live state: a client on
/// its way into mirror mode publishes `is_playing: false` a moment later, and
/// without this rule that stray snapshot hands the session to a silent device
/// while another one is still audible. Every other client then stops mirroring
/// the device it can actually hear.
pub const MAX_SNAPSHOT_QUEUE_LEN: usize = 500;

pub fn accepts_publish(
    current: Option<&PlaybackSnapshot>,
    incoming: &PlaybackSnapshot,
    now_secs: i64,
) -> bool {
    let Some(cur) = current else { return true };
    // The owner is always free to update — including to report that it paused.
    if cur.device_id == incoming.device_id {
        return true;
    }
    // An abandoned owner (>30s stale) relinquishes the session to anyone.
    if is_stale(cur, now_secs) {
        return true;
    }
    // Within the 30s lease — whether the current owner is playing OR freshly
    // paused — only a device that is actively starting to play may take over.
    // An idle/paused heartbeat from another tab must never clobber a paused owner.
    incoming.is_playing
}

/// Publish the active device's state and mirror it to every other client.
#[tauri::command]
pub(crate) fn publish_playback_state_with_emitter(
    state: &PlaybackSyncState,
    snapshot: PlaybackSnapshot,
    emit: impl FnOnce(&str, serde_json::Value),
) -> Result<(), String> {
    if snapshot.device_id.trim().is_empty() {
        return Err("device_id is required".to_string());
    }

    let mut stamped = snapshot;
    stamped.updated_at = now();
    stamped.updated_at_ms = now_ms();
    if let Some(ref mut q) = stamped.queue {
        q.truncate(MAX_SNAPSHOT_QUEUE_LEN);
    }

    {
        let mut guard = state.snapshot.lock().map_err(|e| e.to_string())?;
        if !accepts_publish(guard.as_ref(), &stamped, stamped.updated_at) {
            return Ok(());
        }
        carry_queue_forward(guard.as_ref(), &mut stamped);
        if let Some(ref mut q) = stamped.queue {
            q.truncate(MAX_SNAPSHOT_QUEUE_LEN);
        }
        if let Some(ref q) = stamped.queue {
            if let Ok(mut lkq) = state.last_known_queue.lock() {
                *lkq = Some(q.clone());
            }
        }
        *guard = Some(stamped.clone());
    }

    if let Ok(val) = serde_json::to_value(stamped) {
        emit("playback-state", val);
    }
    Ok(())
}

#[tauri::command]
pub fn publish_playback_state(
    app: AppHandle,
    state: tauri::State<'_, PlaybackSyncState>,
    snapshot: PlaybackSnapshot,
) -> Result<(), String> {
    publish_playback_state_with_emitter(&state, snapshot, |ev, val| {
        crate::emit_all(&app, ev, val);
    })
}

pub(crate) fn get_playback_state_from_state(
    state: &PlaybackSyncState,
) -> Result<Option<PlaybackSnapshot>, String> {
    let guard = state.snapshot.lock().map_err(|e| e.to_string())?;
    let last_q = state
        .last_known_queue
        .lock()
        .ok()
        .and_then(|g| g.clone());
    let now_secs = now();
    let now_millis = now_ms();
    Ok(match guard.clone() {
        Some(mut s) if !is_stale(&s, now_secs) => {
            if s.is_playing {
                let elapsed_secs = if s.updated_at_ms > 0 {
                    (now_millis - s.updated_at_ms).max(0) as f64 / 1000.0
                } else {
                    (now_secs - s.updated_at).max(0) as f64
                };
                let mut pos = (s.position_seconds + elapsed_secs).max(0.0);
                if s.duration_seconds > 0.0 {
                    pos = pos.min(s.duration_seconds);
                }
                s.position_seconds = pos;
            }
            if s.queue.is_none() {
                s.queue = last_q;
            }
            Some(s)
        }
        Some(mut s) if !s.is_playing && (now_secs - s.updated_at) <= PAUSED_TTL_SECONDS => {
            if s.queue.is_none() {
                s.queue = last_q;
            }
            Some(s)
        }
        _ => None,
    })
}

/// Current snapshot, or a paused snapshot retaining `last_known_queue` when paused >30s.
#[tauri::command]
pub fn get_playback_state(
    state: tauri::State<'_, PlaybackSyncState>,
) -> Result<Option<PlaybackSnapshot>, String> {
    get_playback_state_from_state(&state)
}

pub(crate) fn current_or_last_queue_from_state(
    state: &PlaybackSyncState,
) -> Option<Vec<serde_json::Value>> {
    if let Ok(guard) = state.snapshot.lock() {
        let now_secs = now();
        if let Some(ref s) = *guard {
            if (!is_stale(s, now_secs) || !s.is_playing) && s.queue.is_some() {
                return s.queue.clone();
            }
        }
    }
    state.last_known_queue.lock().ok().and_then(|g| g.clone())
}

/// Return the live queue if a fresh snapshot exists, or `last_known_queue` when paused >30s.
pub fn current_or_last_queue(app: &AppHandle) -> Option<Vec<serde_json::Value>> {
    use tauri::Manager;
    let state = app.try_state::<PlaybackSyncState>()?;
    current_or_last_queue_from_state(&state)
}

/// The device currently making sound, if any is fresh.
///
/// The agent needs this: an action it takes on the user's behalf has to reach
/// the speakers that are actually playing, not every client that happens to be
/// open.
pub fn current_owner(app: &AppHandle) -> Option<String> {
    use tauri::Manager;
    let state = app.try_state::<PlaybackSyncState>()?;
    let guard = state.snapshot.lock().ok()?;
    let now_secs = now();
    guard
        .as_ref()
        .filter(|s| !is_stale(s, now_secs))
        .map(|s| s.device_id.clone())
}

/// The active device's snapshot, for tools that report what is playing.
pub fn current_snapshot(app: &AppHandle) -> Option<PlaybackSnapshot> {
    use tauri::Manager;
    let state = app.try_state::<PlaybackSyncState>()?;
    let guard = state.snapshot.lock().ok()?;
    let now_secs = now();
    guard.clone().filter(|s| !is_stale(s, now_secs))
}

pub const ALLOWED_REMOTE_COMMANDS: &[&str] = &[
    "play",
    "pause",
    "next",
    "previous",
    "prev",
    "seek",
    "set_volume",
    "stop",
    "mute",
    "unmute",
    "set_crossfade",
    "transfer",
    "enqueue",
    "insert_next",
    "reorder_queue",
    "clear_queue",
    "remove_queue_index",
    "play_track",
    "set_shuffle",
    "shuffle_toggle",
    "set_repeat",
    "repeat_cycle",
    "apply_eq_preset",
    "set_eq_band",
    "reset_eq",
    "set_auto_eq",
];

pub fn is_remote_command_allowed(command: &str) -> bool {
    ALLOWED_REMOTE_COMMANDS.contains(&command)
}

/// A control request from a device that is *not* the one playing.
///
/// Broadcast verbatim; only the active device acts on it. Keeping the routing
/// here rather than in each client keeps "who obeys what" in one place.
#[allow(clippy::too_many_arguments)]
pub(crate) fn send_remote_command_with_emitter(
    state: &PlaybackSyncState,
    command: String,
    from_device_id: Option<String>,
    target_device_id: Option<String>,
    value: Option<f64>,
    payload: Option<serde_json::Value>,
    emit: impl FnOnce(&str, serde_json::Value),
) -> Result<(), String> {
    if !is_remote_command_allowed(&command) {
        return Err(format!("unsupported remote command: {}", command));
    }

    let owner = {
        let guard = state.snapshot.lock().map_err(|e| e.to_string())?;
        let now_secs = now();
        guard
            .as_ref()
            .filter(|s| !is_stale(s, now_secs))
            .map(|s| s.device_id.clone())
    };

    let from = from_device_id.unwrap_or_default();
    let Some(target) = resolve_remote_target_or_desktop(target_device_id, owner, &from) else {
        return Ok(());
    };

    emit(
        "playback-remote-command",
        serde_json::json!({
            "command": command,
            "value": value,
            "payload": payload,
            "from_device_id": from,
            "target_device_id": target,
        }),
    );
    Ok(())
}

#[tauri::command]
pub fn send_remote_command(
    app: AppHandle,
    state: tauri::State<'_, PlaybackSyncState>,
    command: String,
    from_device_id: Option<String>,
    target_device_id: Option<String>,
    value: Option<f64>,
    payload: Option<serde_json::Value>,
) -> Result<(), String> {
    send_remote_command_with_emitter(
        &state,
        command,
        from_device_id,
        target_device_id,
        value,
        payload,
        |ev, val| {
            crate::emit_all(&app, ev, val);
        },
    )
}

/// Decide which device a remote command is addressed to.
///
/// An explicit target wins — `takeOverPlayback` names the device it is taking
/// from, because by the time the command is dispatched its own snapshot may
/// already have replaced that device as the owner, and the hand-off would be
/// addressed to the taker. Otherwise the current, non-stale owner. A command
/// addressed to its own sender is dropped.
pub fn resolve_remote_target(
    supplied: Option<String>,
    owner: Option<String>,
    from_device_id: &str,
) -> Option<String> {
    let target = supplied
        .filter(|t| !t.trim().is_empty())
        .or(owner)
        .filter(|t| !t.trim().is_empty())?;
    if target == from_device_id {
        return None;
    }
    Some(target)
}

/// Resolve remote target with idle-desktop fallback when `supplied` is absent
/// and no active owner exists within the 30s snapshot lease.
pub fn resolve_remote_target_or_desktop(
    supplied: Option<String>,
    owner: Option<String>,
    from_device_id: &str,
) -> Option<String> {
    let effective_owner = owner
        .filter(|o| !o.trim().is_empty())
        .or_else(|| Some("desktop".to_string()));
    resolve_remote_target(supplied, effective_owner, from_device_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(updated_at: i64) -> PlaybackSnapshot {
        PlaybackSnapshot {
            device_id: "dev-1".into(),
            updated_at,
            ..Default::default()
        }
    }

    #[test]
    fn test_fresh_snapshot_is_not_stale() {
        assert!(!is_stale(&snap(1000), 1000));
        assert!(!is_stale(&snap(1000), 1000 + STALE_AFTER_SECONDS));
    }

    #[test]
    fn test_snapshot_goes_stale_after_the_window() {
        // A device that closed its tab must not keep owning playback forever.
        assert!(is_stale(&snap(1000), 1000 + STALE_AFTER_SECONDS + 1));
    }

    #[test]
    fn test_clock_skew_does_not_mark_future_snapshot_stale() {
        assert!(!is_stale(&snap(2000), 1000));
    }

    #[test]
    fn test_snapshot_roundtrips_through_json() {
        let s = PlaybackSnapshot {
            device_id: "dev-a".into(),
            device_name: "MacBook".into(),
            track: Some(serde_json::json!({ "id": "t1", "title": "Song" })),
            position_seconds: 12.5,
            duration_seconds: 210.0,
            is_playing: true,
            volume: 80.0,
            shuffle: true,
            repeat_mode: "all".into(),
            updated_at: 42,
            updated_at_ms: 42_000,
            queue: Some(vec![serde_json::json!({ "id": "t2" })]),
        };
        let back: PlaybackSnapshot =
            serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.device_id, "dev-a");
        assert_eq!(back.position_seconds, 12.5);
        assert!(back.is_playing);
        assert_eq!(back.repeat_mode, "all");
    }

    #[test]
    fn test_partial_payload_uses_defaults() {
        // Clients may omit fields they do not track yet.
        let s: PlaybackSnapshot = serde_json::from_str(r#"{"device_id":"d1"}"#).unwrap();
        assert_eq!(s.device_id, "d1");
        assert!(!s.is_playing);
        assert!(s.track.is_none());
    }
}

#[cfg(test)]
mod ownership_tests {
    use super::*;

    fn snap(device: &str, playing: bool, age_secs: i64, now_secs: i64) -> PlaybackSnapshot {
        PlaybackSnapshot {
            device_id: device.to_string(),
            is_playing: playing,
            updated_at: now_secs - age_secs,
            ..Default::default()
        }
    }

    const NOW: i64 = 1_000_000;

    #[test]
    fn first_publisher_always_wins() {
        assert!(accepts_publish(None, &snap("web", true, 0, NOW), NOW));
        assert!(accepts_publish(None, &snap("web", false, 0, NOW), NOW));
    }

    #[test]
    fn the_owner_may_report_that_it_paused() {
        let cur = snap("desktop", true, 0, NOW);
        assert!(accepts_publish(
            Some(&cur),
            &snap("desktop", false, 0, NOW),
            NOW
        ));
    }

    #[test]
    fn a_device_starting_playback_takes_the_session_over() {
        let cur = snap("desktop", true, 0, NOW);
        assert!(accepts_publish(Some(&cur), &snap("web", true, 0, NOW), NOW));
    }

    /// The bug: a client entering mirror mode published `is_playing: false`,
    /// stole ownership from the device that was still audible, and every other
    /// client then dropped out of mirroring.
    #[test]
    fn a_silent_device_cannot_steal_a_playing_session() {
        let cur = snap("web", true, 0, NOW);
        assert!(!accepts_publish(
            Some(&cur),
            &snap("desktop", false, 0, NOW),
            NOW
        ));
    }

    #[test]
    fn a_fresh_paused_owner_is_not_clobbered_by_idle_heartbeat_from_another_tab() {
        let cur = snap("desktop", false, 0, NOW);
        // Idle/paused heartbeat from another tab within 30s lease must be rejected
        assert!(!accepts_publish(
            Some(&cur),
            &snap("web", false, 0, NOW),
            NOW
        ));
        // Another tab actively pressing play CAN take over a paused owner
        assert!(accepts_publish(
            Some(&cur),
            &snap("web", true, 0, NOW),
            NOW
        ));
        // Once the paused owner's 30s lease expires, even an idle snapshot may update
        let stale_paused = snap("desktop", false, STALE_AFTER_SECONDS + 1, NOW);
        assert!(accepts_publish(
            Some(&stale_paused),
            &snap("web", false, 0, NOW),
            NOW
        ));
    }

    #[test]
    fn an_abandoned_owner_does_not_hold_the_session() {
        let cur = snap("desktop", true, STALE_AFTER_SECONDS + 1, NOW);
        assert!(accepts_publish(
            Some(&cur),
            &snap("web", false, 0, NOW),
            NOW
        ));
    }
}

#[cfg(test)]
mod queue_tests {
    use super::*;

    fn with_queue(device: &str, queue: Option<Vec<&str>>) -> PlaybackSnapshot {
        PlaybackSnapshot {
            device_id: device.to_string(),
            queue: queue.map(|q| {
                q.into_iter()
                    .map(|t| serde_json::json!({"id": t}))
                    .collect()
            }),
            ..Default::default()
        }
    }

    fn ids(s: &PlaybackSnapshot) -> Vec<String> {
        s.queue
            .as_ref()
            .map(|q| {
                q.iter()
                    .map(|t| t["id"].as_str().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Position ticks omit the queue to stay small; dropping it there would
    /// leave the session queue-less a second after it was set.
    #[test]
    fn an_omitted_queue_keeps_the_one_already_published() {
        let current = with_queue("desktop", Some(vec!["b", "c"]));
        let mut incoming = with_queue("desktop", None);
        carry_queue_forward(Some(&current), &mut incoming);
        assert_eq!(ids(&incoming), vec!["b", "c"]);
    }

    #[test]
    fn a_supplied_queue_replaces_the_old_one() {
        let current = with_queue("desktop", Some(vec!["b", "c"]));
        let mut incoming = with_queue("desktop", Some(vec!["x"]));
        carry_queue_forward(Some(&current), &mut incoming);
        assert_eq!(ids(&incoming), vec!["x"]);
    }

    /// An explicitly empty queue is a real state — the last track is playing —
    /// and must not be silently refilled from history.
    #[test]
    fn an_explicitly_empty_queue_is_respected() {
        let current = with_queue("desktop", Some(vec!["b", "c"]));
        let mut incoming = with_queue("desktop", Some(vec![]));
        carry_queue_forward(Some(&current), &mut incoming);
        assert!(incoming.queue.is_some());
        assert!(ids(&incoming).is_empty());
    }

    #[test]
    fn another_device_does_not_inherit_the_queue() {
        let current = with_queue("desktop", Some(vec!["b", "c"]));
        let mut incoming = with_queue("browser", None);
        carry_queue_forward(Some(&current), &mut incoming);
        assert!(incoming.queue.is_none());
    }

    #[test]
    fn the_first_publisher_has_nothing_to_inherit() {
        let mut incoming = with_queue("desktop", None);
        carry_queue_forward(None, &mut incoming);
        assert!(incoming.queue.is_none());
    }
}

#[cfg(test)]
mod remote_target_tests {
    use super::{resolve_remote_target, resolve_remote_target_or_desktop};

    #[test]
    fn an_explicit_target_wins_over_the_current_owner() {
        // takeOverPlayback publishes and sends `transfer` concurrently; if the
        // publish lands first the owner is already the taker.
        let t = resolve_remote_target(Some("desktop".into()), Some("browser".into()), "browser");
        assert_eq!(t.as_deref(), Some("desktop"));
    }

    #[test]
    fn without_an_explicit_target_the_owner_is_addressed() {
        let t = resolve_remote_target(None, Some("desktop".into()), "phone");
        assert_eq!(t.as_deref(), Some("desktop"));
    }

    /// The bug: an absent owner produced an empty target, and every client that
    /// was not mirroring read "" as "addressed to me".
    #[test]
    fn no_owner_means_no_command() {
        assert_eq!(resolve_remote_target(None, None, "phone"), None);
        assert_eq!(
            resolve_remote_target(Some("  ".into()), None, "phone"),
            None
        );
    }

    #[test]
    fn a_device_is_never_told_to_obey_itself() {
        assert_eq!(
            resolve_remote_target(None, Some("phone".into()), "phone"),
            None
        );
        assert_eq!(
            resolve_remote_target(Some("phone".into()), Some("desktop".into()), "phone"),
            None
        );
    }

    #[test]
    fn idle_desktop_fallback_addresses_desktop_when_owner_absent_and_drops_self() {
        // Cold-boot / paused >30s: remote CLI/browser omits target_device_id -> falls back to "desktop"
        assert_eq!(
            resolve_remote_target_or_desktop(None, None, "cli-paired-1").as_deref(),
            Some("desktop")
        );
        // Active browser owner still wins over idle desktop fallback
        assert_eq!(
            resolve_remote_target_or_desktop(None, Some("browser-1".into()), "cli-paired-1")
                .as_deref(),
            Some("browser-1")
        );
        // Desktop itself does not loop commands back to itself when idle
        assert_eq!(
            resolve_remote_target_or_desktop(None, None, "desktop"),
            None
        );
    }
}

#[cfg(test)]
mod allowlist_tests {
    use super::*;

    #[test]
    fn test_remote_command_allowlist_accepts_m5_commands() {
        // M5 required commands: "prev", "shuffle_toggle", "repeat_cycle"
        assert!(is_remote_command_allowed("prev"));
        assert!(is_remote_command_allowed("shuffle_toggle"));
        assert!(is_remote_command_allowed("repeat_cycle"));

        // Pre-existing commands alongside them
        assert!(is_remote_command_allowed("previous"));
        assert!(is_remote_command_allowed("set_shuffle"));
        assert!(is_remote_command_allowed("set_repeat"));
        assert!(is_remote_command_allowed("play"));
        assert!(is_remote_command_allowed("pause"));
        assert!(is_remote_command_allowed("next"));
        assert!(is_remote_command_allowed("seek"));
        assert!(is_remote_command_allowed("set_volume"));
        assert!(is_remote_command_allowed("stop"));
        assert!(is_remote_command_allowed("transfer"));
        assert!(is_remote_command_allowed("enqueue"));
        assert!(is_remote_command_allowed("insert_next"));
        assert!(is_remote_command_allowed("reorder_queue"));
        assert!(is_remote_command_allowed("play_track"));

        // Newly added EQ, queue, mute, and crossfade remote commands
        for cmd in [
            "apply_eq_preset",
            "set_eq_band",
            "reset_eq",
            "set_auto_eq",
            "clear_queue",
            "remove_queue_index",
            "mute",
            "unmute",
            "set_crossfade",
        ] {
            assert!(is_remote_command_allowed(cmd), "expected {} to be allowed", cmd);
        }

        // Unsupported commands must be rejected
        assert!(!is_remote_command_allowed("unsupported_command"));
        assert!(!is_remote_command_allowed("drop_database"));
    }
}

