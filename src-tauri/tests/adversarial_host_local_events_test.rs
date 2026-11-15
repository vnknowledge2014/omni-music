//! Adversarial stress test harness for Milestone 3 (G4):
//! Host-local event gating and desktop-only capability restrictions.
//!
//! Evaluates:
//! 1. Complete coverage of `is_host_local_event` across all `os-media-*` events.
//! 2. Gating of dangerous host-local events (`agent-confirm-destructive`, `fix-metadata-progress`, `audio-*`).
//! 3. Preservation of shared/cross-device event broadcasting (`playback-state`, `library-updated`, etc.).
//! 4. Boundary conditions and case sensitivity for event filtering.
//! 5. Simulated broadcast channel stress test ensuring zero host-local leakage under load.
//! 6. Complete rejection of all `DESKTOP_ONLY_COMMANDS` from `EXPOSED_COMMANDS` over HTTP.

use app_lib::is_host_local_event;
use app_lib::server::{is_exposed, EXPOSED_COMMANDS};
use serde_json::json;
use tokio::sync::broadcast;

#[test]
fn test_all_os_media_events_are_host_local() {
    let os_media_events = [
        "os-media-play",
        "os-media-pause",
        "os-media-toggle",
        "os-media-next",
        "os-media-prev",
        "os-media-stop",
        "os-media-seek",
        "os-media-fastforward",
        "os-media-rewind",
        "os-media-volume-up",
        "os-media-volume-down",
        "os-media-mute",
        "os-media-custom-handler",
        "os-media-repeat",
        "os-media-shuffle",
    ];

    for event in os_media_events {
        assert!(
            is_host_local_event(event),
            "Event '{event}' MUST be identified as host-local but was not"
        );
    }
}

#[test]
fn test_desktop_critical_events_are_host_local() {
    let critical_events = [
        "agent-confirm-destructive",
        "fix-metadata-progress",
        "audio-position",
        "audio-ended",
        "audio-duration",
        "audio-error",
        "room-audio-position",
        "room-audio-ended",
        "room-audio-duration",
        "room-audio-error",
    ];

    for event in critical_events {
        assert!(
            is_host_local_event(event),
            "Critical event '{event}' MUST be host-local to prevent remote execution/desync"
        );
    }
}

#[test]
fn test_shared_events_are_never_blocked_as_host_local() {
    let shared_events = [
        "playback-state",
        "playback-remote-command",
        "library-updated",
        "download-progress",
        "shazam-state",
        "playlists_changed",
        "playlist-updated",
        "favorites-updated",
        "metadata_fixed",
        "queue-changed",
        "track-changed",
        "player-status",
        "lyrics-updated",
        "device-connected",
        "device-disconnected",
    ];

    for event in shared_events {
        assert!(
            !is_host_local_event(event),
            "Shared event '{event}' MUST broadcast to remote clients but was marked host-local"
        );
    }
}

#[test]
fn test_event_gating_boundary_and_adversarial_cases() {
    // Exact match vs substring:
    // "agent-confirm-destructive-extra" should NOT match the exact string "agent-confirm-destructive"
    assert!(
        !is_host_local_event("agent-confirm-destructive-extra"),
        "Exact match should not trigger on suffix-appended string"
    );

    // "os-media" without trailing hyphen should not match starts_with("os-media-")
    assert!(
        !is_host_local_event("os-media"),
        "'os-media' without hyphen should not match starts_with('os-media-')"
    );

    // Prefix variations:
    assert!(
        !is_host_local_event("prefix-os-media-play"),
        "Prefix-prepended string must not match starts_with('os-media-')"
    );

    // Empty and arbitrary strings:
    assert!(!is_host_local_event(""));
    assert!(!is_host_local_event("random-event-name"));
}

#[tokio::test]
async fn test_broadcast_stream_leakage_adversarial_simulation() {
    let (tx, mut rx) = broadcast::channel::<String>(1024);

    let host_local_samples = [
        "os-media-play",
        "os-media-pause",
        "os-media-next",
        "os-media-prev",
        "agent-confirm-destructive",
        "fix-metadata-progress",
        "audio-position",
        "audio-ended",
        "audio-duration",
        "audio-error",
        "room-audio-position",
        "room-audio-ended",
        "room-audio-duration",
        "room-audio-error",
    ];

    let shared_samples = [
        "playback-state",
        "library-updated",
        "download-progress",
        "playlists_changed",
        "favorites-updated",
    ];

    // Emit 1000 events: 500 host-local, 500 shared
    let mut expected_shared_count = 0;
    for i in 0..1000 {
        let (event_name, is_host) = if i % 2 == 0 {
            (host_local_samples[i % host_local_samples.len()], true)
        } else {
            expected_shared_count += 1;
            (shared_samples[i % shared_samples.len()], false)
        };

        // Mirror server::broadcast_event logic:
        if !is_host_local_event(event_name) {
            let frame = serde_json::to_string(&json!({
                "event": event_name,
                "payload": { "seq": i, "data": "test" },
            }))
            .unwrap();
            let _ = tx.send(frame);
        } else {
            // Drop host-local event
            assert!(is_host, "Expected host-local event to be dropped");
        }
    }

    // Collect all received events
    let mut received_count = 0;
    while let Ok(msg) = rx.try_recv() {
        received_count += 1;
        let parsed: serde_json::Value = serde_json::from_str(&msg).unwrap();
        let ev = parsed["event"].as_str().unwrap();

        // Adversarial check: ZERO host-local events must ever appear in broadcast
        assert!(
            !is_host_local_event(ev),
            "CRITICAL SECURITY LEAK: Host-local event '{ev}' leaked into broadcast stream!"
        );
    }

    assert_eq!(
        received_count, expected_shared_count,
        "All shared events must be delivered without loss"
    );
    assert_eq!(received_count, 500);
}

#[test]
fn test_desktop_only_operations_strictly_rejected_from_exposed_commands() {
    let desktop_only_operations = [
        "scan_folder",
        "remove_library_folder",
        "install_siri_shortcut",
        "import_files",
        "delete_track",
        "fix_metadata",
        "convert_stream_to_download",
        "process_download_followup",
        "resolve_stream_matches",
        "prefetch_stream",
        "set_api_key",
        "has_api_key",
        "set_mini_player",
        "get_pending_deep_link",
        "update_os_metadata",
        "update_os_playback_state",
        "open_web_ui",
        "get_server_info",
        "set_lan_access",
        "audio_play",
        "audio_pause",
        "audio_resume",
        "audio_seek",
        "audio_set_volume",
        "audio_set_eq_band",
        "audio_switch_source",
        "fingerprint_stream",
        "shazam_recognize",
        "shazam_stop",
        "align_lyrics_with_ai",
        "list_paired_devices_cmd",
        "start_pairing_cmd",
    ];

    for cmd in desktop_only_operations {
        assert!(
            !is_exposed(cmd),
            "SECURITY VIOLATION: Desktop-only command '{cmd}' is exposed over HTTP!"
        );
        assert!(
            !EXPOSED_COMMANDS.contains(&cmd),
            "SECURITY VIOLATION: EXPOSED_COMMANDS explicitly contains '{cmd}'!"
        );
    }
}
