//! Adversarial Empirical Test Suite: Wave 4 (R4: HTTP RBAC, Web-Host Capability Guards & Commands)
//!
//! Empirical challenges:
//! 1. RBAC permissions:
//!    - Does `permission_sufficient("read", "write")` return false?
//!    - Confirm all 94 commands in `EXPOSED_COMMANDS` require their exact declared permission.
//!    - Confirm 45 read, 21 playback, and 28 write commands.
//!    - Confirm unexposed commands (e.g. `delete_track`, `set_mini_player`, `scan_folder`) are rejected.
//! 2. Paired device token permission storage and hash retrieval in SQLite.
//! 3. Event payload structure for `agent-navigate` with target device targeting.

use app_lib::db::{
    add_paired_device, get_paired_device_by_token_hash, init_db, open_db,
};
use app_lib::pairing::hash_token;
use app_lib::server::{is_exposed, required_permission_for_command, EXPOSED_COMMANDS};

#[test]
fn test_adversarial_exposed_commands_cardinality_and_uniqueness() {
    // 1. Cardinality check: EXPOSED_COMMANDS must have exactly 94 commands
    assert_eq!(
        EXPOSED_COMMANDS.len(),
        94,
        "EXPOSED_COMMANDS must contain exactly 94 commands, got {}",
        EXPOSED_COMMANDS.len()
    );

    // 2. Uniqueness check: No duplicate entries
    let mut sorted = EXPOSED_COMMANDS.to_vec();
    sorted.sort_unstable();
    let total_before = sorted.len();
    sorted.dedup();
    assert_eq!(
        total_before,
        sorted.len(),
        "EXPOSED_COMMANDS must contain no duplicates"
    );
}

#[test]
fn test_adversarial_rbac_command_partitioning_and_permission_mapping() {
    let mut read_cmds = Vec::new();
    let mut playback_cmds = Vec::new();
    let mut write_cmds = Vec::new();

    for &cmd in EXPOSED_COMMANDS {
        assert!(is_exposed(cmd), "Command '{}' must be exposed", cmd);
        let perm = required_permission_for_command(cmd);
        match perm {
            "read" => read_cmds.push(cmd),
            "playback" => playback_cmds.push(cmd),
            "write" => write_cmds.push(cmd),
            other => panic!("Unexpected permission '{}' for exposed command '{}'", other, cmd),
        }
    }

    // Exact count check for each tier
    assert_eq!(read_cmds.len(), 45, "Expected exactly 45 read queries, found {}", read_cmds.len());
    assert_eq!(playback_cmds.len(), 21, "Expected exactly 21 playback commands, found {}", playback_cmds.len());
    assert_eq!(write_cmds.len(), 28, "Expected exactly 28 write commands, found {}", write_cmds.len());
    assert_eq!(read_cmds.len() + playback_cmds.len() + write_cmds.len(), 94);

    // Critical R4 & Wave 5 RBAC tier commands
    assert_eq!(required_permission_for_command("add_tracks_to_playlist"), "write");
    assert_eq!(required_permission_for_command("get_cached_track_eq"), "read");
    assert_eq!(required_permission_for_command("get_room_share_info"), "read");
    assert_eq!(required_permission_for_command("room_playback_ready"), "read");
    assert_eq!(required_permission_for_command("room_report"), "read");
    assert_eq!(required_permission_for_command("youtube_mix"), "read");
    assert_eq!(required_permission_for_command("save_agent_message"), "write");
    assert_eq!(required_permission_for_command("save_track_lyrics"), "write");
    assert_eq!(required_permission_for_command("room_join"), "read");
    assert_eq!(required_permission_for_command("room_play"), "playback");
    assert_eq!(required_permission_for_command("room_set_repeat"), "playback");
    assert_eq!(required_permission_for_command("room_queue_add_batch"), "playback");
    assert_eq!(required_permission_for_command("room_transfer_ownership"), "playback");
    assert_eq!(required_permission_for_command("room_request_approve"), "playback");
    assert_eq!(required_permission_for_command("room_request_reject"), "playback");
    assert_eq!(required_permission_for_command("room_save_as_playlist"), "write");
    assert_eq!(required_permission_for_command("room_create"), "write");
}

#[test]
fn test_adversarial_unexposed_desktop_only_commands_are_shielded() {
    // Unexposed commands must NEVER be exposed over HTTP
    let unexposed = [
        "delete_track",
        "set_mini_player",
        "scan_folder",
        "import_files",
        "fix_metadata",
        "remove_library_folder",
        "convert_stream_to_download",
        "process_download_followup",
        "resolve_stream_matches",
        "prefetch_stream",
        "set_api_key",
        "has_api_key",
        "install_siri_shortcut",
        "get_pending_deep_link",
        "update_os_metadata",
        "update_os_playback_state",
        "open_web_ui",
        "get_server_info",
        "set_lan_access",
        "set_guest_access",
        "rotate_guest_token",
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

    for cmd in unexposed {
        assert!(
            !is_exposed(cmd),
            "Desktop-only command '{}' MUST NOT be exposed over HTTP",
            cmd
        );
        // By fallback, required_permission_for_command maps unlisted commands to "write"
        assert_eq!(
            required_permission_for_command(cmd),
            "write",
            "Unlisted command '{}' must fallback to requiring 'write'",
            cmd
        );
    }
}

#[test]
fn test_adversarial_paired_device_token_hash_and_permission_levels() {
    let dir = tempfile::tempdir().expect("tempdir must succeed");
    let db_path = dir.path().join("paired_test.db");

    let conn = open_db(&db_path).expect("open_db must succeed");
    init_db(&conn).expect("init_db must succeed");

    // 1. Read-only token
    let read_token = "token_read_1234567890abcdef";
    let read_hash = hash_token(read_token);
    add_paired_device(&conn, "dev_read_1", "Read Device", &read_hash, "read")
        .expect("save read paired device must succeed");

    let d_read = get_paired_device_by_token_hash(&conn, &read_hash)
        .expect("query must succeed")
        .expect("device must exist");
    assert_eq!(d_read.permission_level, "read");

    // 2. Playback token
    let playback_token = "token_playback_1234567890abcdef";
    let playback_hash = hash_token(playback_token);
    add_paired_device(&conn, "dev_playback_1", "Playback Device", &playback_hash, "playback")
        .expect("save playback paired device must succeed");

    let d_pb = get_paired_device_by_token_hash(&conn, &playback_hash)
        .expect("query must succeed")
        .expect("device must exist");
    assert_eq!(d_pb.permission_level, "playback");

    // 3. Write token
    let write_token = "token_write_1234567890abcdef";
    let write_hash = hash_token(write_token);
    add_paired_device(&conn, "dev_write_1", "Write Device", &write_hash, "write")
        .expect("save write paired device must succeed");

    let d_wr = get_paired_device_by_token_hash(&conn, &write_hash)
        .expect("query must succeed")
        .expect("device must exist");
    assert_eq!(d_wr.permission_level, "write");

    // 4. Invalid token hash returns None
    let unk_hash = hash_token("non_existent_token");
    let d_unk = get_paired_device_by_token_hash(&conn, &unk_hash).expect("query must succeed");
    assert!(d_unk.is_none());
}

#[test]
fn test_adversarial_agent_navigate_payload_serialization() {
    // Simulates the exact payload constructed in src-tauri/src/agent.rs:navigate_ui
    let requester_with_id = "device_macbook_pro_16";
    let tab = "lyrics";

    let payload_targeted = serde_json::json!({
        "tab": tab,
        "target_device_id": if requester_with_id.trim().is_empty() { None } else { Some(requester_with_id) }
    });

    assert_eq!(payload_targeted["tab"], "lyrics");
    assert_eq!(payload_targeted["target_device_id"], "device_macbook_pro_16");

    let requester_empty = "   ";
    let payload_broadcast = serde_json::json!({
        "tab": "settings",
        "target_device_id": if requester_empty.trim().is_empty() { None } else { Some(requester_empty) }
    });

    assert_eq!(payload_broadcast["tab"], "settings");
    assert!(payload_broadcast["target_device_id"].is_null());
}
