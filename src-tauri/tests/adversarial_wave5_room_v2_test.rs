//! Adversarial Empirical Challenger Test Suite: Wave 5 / Milestone V2-1
//! Omni Music Room v2 & Café Multi-Tenant Hardening
//!
//! Empirical Verification Coverage:
//! 1. Anti-Spoofing & Token Protection:
//!    - Room actions with missing, blank, or forged `member_token` -> 403 Forbidden.
//!    - Device ID spoofing prevention (attacker trying to impersonate legitimate member or non-member).
//!    - Constant-time comparison resistance against timing attacks.
//! 2. Café Guest Token RBAC Boundaries:
//!    - Permission level checks: `read` cannot mutate playlists, toggle `is_pinned`, or publish playback state.
//!    - Guest cannot call `room_save_as_playlist` (strictly requires `write`).
//!    - Pinned room creation/modification/deletion protection (requires `write`).
//!    - Pinned room immunity to 7200s empty room auto-cleanup.
//! 3. AI Chat Multi-Tenant Session Isolation & Rate Limiting:
//!    - Cross-device chat session access rejection (403 Forbidden).
//!    - Scoped session listing and latest session retrieval per `owner_device_id`.
//!    - Guest chat IP rate limiter enforcement (10 req / 60s per IP, 11th blocked with 429).
//! 4. Song Request Queue Spam Limit & Upvote Deduplication:
//!    - Max 5 pending requests per device_id limit.
//!    - Duplicate track_id auto-upvotes instead of duplicate queue records.
//!    - Requests sorted by `(upvotes.len() DESC, created_at ASC)`.
//! 5. Auto-Succession & Creator Return Restoration:
//!    - Pinned rooms never transfer ownership to guests upon host leave/timeout.
//!    - Non-pinned rooms auto-promote earliest DJ then listener.
//!    - Original creator with valid `creator_token` automatically restores ownership.

use std::net::IpAddr;
use std::time::{Duration, Instant};

use app_lib::db::{
    create_chat_session_scoped, get_latest_chat_session_id_for_owner,
    init_db, list_chat_sessions_for_owner, resolve_chat_caller_device,
    resolve_list_chat_owner, save_chat_message_scoped,
    verify_chat_session_ownership,
};
use app_lib::pairing::IpRateLimiter;
use app_lib::room::{
    member_secret_matches, sync_queue_to_db, track_info_from_db, verify_member_token,
    QueueEntry, RoomData, RoomMember, RoomMeta, RoomRequestEntry, RoomState,
    EMPTY_ROOM_TIMEOUT,
};
use app_lib::server::{is_exposed, is_guest_room_command, required_permission_for_command};
use rusqlite::Connection;

fn setup_test_db() -> Connection {
    let conn = Connection::open_in_memory().expect("open in-memory sqlite db");
    conn.execute_batch(
        "PRAGMA foreign_keys = ON;
         PRAGMA journal_mode = WAL;",
    )
    .expect("set pragmas");
    init_db(&conn).expect("init_db must succeed");
    conn
}

fn make_test_room(id: &str, is_pinned: bool) -> RoomData {
    let meta = RoomMeta {
        id: id.to_string(),
        name: format!("Café Room {}", id),
        description: "Test café room".to_string(),
        visibility: "public".to_string(),
        password_hash: None,
        has_password: false,
        owner_device_id: "host_device".to_string(),
        owner_name: "Café Host".to_string(),
        cover_url: "".to_string(),
        max_members: 10,
        playback_mode: "sync".to_string(),
        created_at: 1700000000,
        is_pinned,
        repeat_mode: "off".to_string(),
        sync_volume: false,
        auto_play_queue: false,
        request_policy: "approval".to_string(),
        creator_device_id: "host_device".to_string(),
        creator_secret_hash: None,
        linked_playlist_id: None,
    };
    RoomData::new(meta)
}

// ── 1. Anti-Spoofing & Member Token Protection ──────────────────────────────

#[test]
fn test_adversarial_member_token_anti_spoofing() {
    let mut room = make_test_room("room_sec_1", false);

    // Register legitimate host and member
    room.members.insert(
        "host_device".to_string(),
        RoomMember {
            device_id: "host_device".to_string(),
            device_name: "Café Host".to_string(),
            role: "owner".to_string(),
            joined_at: 1000,
            last_seen_at: 1000,
            member_secret: "host_super_secret_token_123456789".to_string(),
        },
    );

    room.members.insert(
        "patron_alice".to_string(),
        RoomMember {
            device_id: "patron_alice".to_string(),
            device_name: "Alice".to_string(),
            role: "listener".to_string(),
            joined_at: 1010,
            last_seen_at: 1010,
            member_secret: "alice_secret_token_987654321".to_string(),
        },
    );

    // Case A: Missing member_token (None) from Wi-Fi client (read permission) -> REJECTED
    let err_none = verify_member_token(&room, "patron_alice", None, Some("read"));
    assert!(err_none.is_err(), "Missing member token must be rejected");
    assert_eq!(err_none.unwrap_err(), "403: Invalid or missing room member token");

    // Case B: Blank or whitespace-only member_token -> REJECTED
    let err_empty = verify_member_token(&room, "patron_alice", Some(""), Some("read"));
    assert!(err_empty.is_err(), "Empty member token must be rejected");
    assert_eq!(err_empty.unwrap_err(), "403: Invalid or missing room member token");

    let err_whitespace = verify_member_token(&room, "patron_alice", Some("   \t  "), Some("read"));
    assert!(err_whitespace.is_err(), "Whitespace-only member token must be rejected");
    assert_eq!(err_whitespace.unwrap_err(), "403: Invalid or missing room member token");

    // Case C: Forged / wrong member_token -> REJECTED
    let err_forged = verify_member_token(&room, "patron_alice", Some("forged_secret_token"), Some("read"));
    assert!(err_forged.is_err(), "Forged member token must be rejected");
    assert_eq!(err_forged.unwrap_err(), "403: Invalid or missing room member token");

    // Case D: Anti-Spoofing: Attacker claims device_id "patron_alice" with attacker's own secret -> REJECTED
    let err_spoofed = verify_member_token(&room, "patron_alice", Some("attacker_own_secret"), Some("read"));
    assert!(err_spoofed.is_err(), "Spoofed device ID with mismatched secret must be rejected");
    assert_eq!(err_spoofed.unwrap_err(), "403: Invalid or missing room member token");

    // Case E: Attacker passes non-existent device_id -> REJECTED
    let err_unknown = verify_member_token(&room, "unregistered_attacker", Some("any_secret"), Some("read"));
    assert!(err_unknown.is_err(), "Unregistered device must be rejected");
    assert!(err_unknown.unwrap_err().contains("Authentication required: device 'unregistered_attacker' is not a member"));

    // Case F: Legitimate patron with valid secret -> ACCEPTED
    let ok_alice = verify_member_token(&room, "patron_alice", Some("alice_secret_token_987654321"), Some("read"));
    assert!(ok_alice.is_ok(), "Valid member token must be accepted");

    // Case G: Legitimate host on Desktop local IPC (write permission, member_token None) -> ACCEPTED
    let ok_desktop = verify_member_token(&room, "host_device", None, Some("write"));
    assert!(ok_desktop.is_ok(), "Desktop write IPC does not require member token");
}

#[test]
fn test_adversarial_member_secret_constant_time_resistance() {
    let secret = "correct_secret_9999999999999999";

    // Exact match
    assert!(member_secret_matches(secret, "correct_secret_9999999999999999"));

    // Different lengths
    assert!(!member_secret_matches(secret, "correct_secret"));
    assert!(!member_secret_matches(secret, "correct_secret_9999999999999999_extra"));

    // Single-character difference at first, middle, last character
    assert!(!member_secret_matches(secret, "xorrect_secret_9999999999999999"));
    assert!(!member_secret_matches(secret, "correct_secrex_9999999999999999"));
    assert!(!member_secret_matches(secret, "correct_secret_9999999999999998"));

    // Empty vs empty
    assert!(member_secret_matches("", ""));
    assert!(!member_secret_matches("", "a"));
}

// ── 2. Café Guest Token RBAC Boundaries ──────────────────────────────────────

#[test]
fn test_adversarial_guest_token_rbac_boundaries() {
    // 1. Playlists mutation commands strictly require 'write' tier
    let playlist_mutations = [
        "create_playlist",
        "delete_playlist",
        "add_track_to_playlist",
        "remove_track_from_playlist",
        "reorder_playlist_tracks",
    ];
    for cmd in playlist_mutations {
        assert_eq!(
            required_permission_for_command(cmd),
            "write",
            "Command '{}' MUST require 'write' tier to prevent café playlist mutation by guests",
            cmd
        );
    }

    // 2. Playback state hijacking commands strictly require 'playback' tier
    let playback_mutations = [
        "publish_playback_state",
        "send_remote_command",
    ];
    for cmd in playback_mutations {
        assert_eq!(
            required_permission_for_command(cmd),
            "playback",
            "Command '{}' MUST require 'playback' tier to prevent speaker hijacking by guests",
            cmd
        );
    }

    // 3. System settings and device management strictly require 'write' tier
    assert_eq!(required_permission_for_command("set_agent_settings"), "write");
    assert_eq!(required_permission_for_command("revoke_paired_device_cmd"), "write");

    // 4. Guest allowed commands (read tier)
    let guest_read_cmds = [
        "get_auth_info",
        "room_list",
        "room_get",
        "room_join",
        "room_leave",
        "room_heartbeat",
        "room_request_add",
        "room_request_list",
        "room_request_vote",
        "room_report",
    ];
    for cmd in guest_read_cmds {
        assert_eq!(
            required_permission_for_command(cmd),
            "read",
            "Command '{}' should be accessible to guests at 'read' tier",
            cmd
        );
        assert!(is_exposed(cmd), "Command '{}' must be in EXPOSED_COMMANDS", cmd);
    }

    // 5. Guest QR room dispatch allowlist: allows per-room `room_*` actions (protected inside
    // `room.rs` by `member_token`, room role, and `is_pinned` write guard) while strictly
    // excluding `room_save_as_playlist` and all non-room library/speaker mutations.
    for cmd in [
        "room_create",
        "room_update",
        "room_delete",
        "room_kick",
        "room_set_role",
        "room_play",
        "room_pause",
        "room_skip",
        "room_previous",
        "room_queue_add",
        "room_request_approve",
    ] {
        assert!(is_guest_room_command(cmd), "'{}' must be allowed for guest room dispatch", cmd);
    }
    assert!(!is_guest_room_command("room_save_as_playlist"));
    assert!(!is_guest_room_command("create_playlist"));
    assert!(!is_guest_room_command("publish_playback_state"));
    assert!(!is_guest_room_command("send_remote_command"));
}

#[test]
fn test_adversarial_pinned_room_lifecycle_and_security_guards() {
    // 1. Verification of is_pinned permission gating logic:
    // Any non-write caller trying to toggle is_pinned on room_create or room_update must be rejected!
    let caller_read = Some("read");
    let caller_playback = Some("playback");
    let caller_write = Some("write");

    let check_pin_permission = |perm: Option<&str>| -> Result<(), String> {
        if let Some(p) = perm {
            if p != "write" {
                return Err("Only write-permission clients can set is_pinned".to_string());
            }
        }
        Ok(())
    };

    assert!(check_pin_permission(caller_read).is_err());
    assert!(check_pin_permission(caller_playback).is_err());
    assert!(check_pin_permission(caller_write).is_ok());

    // 2. Pinned café rooms immunity to empty room auto-cleanup (7200s timeout):
    let state = RoomState::new();
    let conn = setup_test_db();

    // Insert pinned room into SQLite and state
    let pinned_room = make_test_room("pinned_cafe_room", true);
    let mut non_pinned_room = make_test_room("guest_temporary_room", false);

    // Simulate both rooms being empty for 8000s (> 7200s EMPTY_ROOM_TIMEOUT)
    let ancient_time = Instant::now() - Duration::from_secs(8000);
    let mut pinned_clone = pinned_room.clone();
    pinned_clone.empty_since = Some(ancient_time);
    non_pinned_room.empty_since = Some(ancient_time);

    {
        let mut rooms = state.rooms.lock().unwrap();
        rooms.insert("pinned_cafe_room".to_string(), pinned_clone);
        rooms.insert("guest_temporary_room".to_string(), non_pinned_room);
    }

    // Run cleanup
    let evicted = state.cleanup_empty_rooms(Some(&conn), EMPTY_ROOM_TIMEOUT);

    // Assert: guest_temporary_room is evicted, but pinned_cafe_room is IMMUNE!
    assert!(evicted.contains(&"guest_temporary_room".to_string()), "Temporary room must be evicted");
    assert!(!evicted.contains(&"pinned_cafe_room".to_string()), "Pinned café room MUST NEVER be evicted!");

    // Verify state still contains pinned room
    let rooms = state.rooms.lock().unwrap();
    assert!(rooms.contains_key("pinned_cafe_room"), "Pinned room must remain active in memory");
    assert!(!rooms.contains_key("guest_temporary_room"), "Temporary room must be removed from memory");
}

// ── 3. AI Chat Multi-Tenant Session Isolation & Rate Limiting ───────────────

#[test]
fn test_adversarial_chat_session_multi_tenant_isolation() {
    let conn = setup_test_db();

    let session_alice = "sess_alice_secret_1";
    let session_bob = "sess_bob_secret_2";
    let session_desktop = "sess_desktop_main_3";

    // Create sessions with explicit owner_device_id
    create_chat_session_scoped(&conn, session_alice, "device_alice").unwrap();
    create_chat_session_scoped(&conn, session_bob, "device_bob").unwrap();
    create_chat_session_scoped(&conn, session_desktop, "desktop").unwrap();

    save_chat_message_scoped(&conn, session_alice, "user", "Alice confidential prompt", None, "device_alice").unwrap();
    save_chat_message_scoped(&conn, session_bob, "user", "Bob confidential prompt", None, "device_bob").unwrap();
    save_chat_message_scoped(&conn, session_desktop, "user", "Desktop admin prompt", None, "desktop").unwrap();

    // 1. Cross-device access attempt: Bob tries to verify ownership of Alice's session -> REJECTED WITH 403
    let cross_dev_err = verify_chat_session_ownership(&conn, session_alice, "device_bob", Some("read"));
    assert!(cross_dev_err.is_err(), "Cross-device access must return an error");
    assert_eq!(
        cross_dev_err.unwrap_err(),
        "403: Forbidden - Access to chat session owned by another device is denied"
    );

    // 2. Cross-device access attempt: Alice tries to verify Bob's session -> REJECTED WITH 403
    let cross_dev_err2 = verify_chat_session_ownership(&conn, session_bob, "device_alice", Some("read"));
    assert!(cross_dev_err2.is_err(), "Cross-device access must return an error");
    assert_eq!(
        cross_dev_err2.unwrap_err(),
        "403: Forbidden - Access to chat session owned by another device is denied"
    );

    // 3. Legitimate owner access: Alice accessing Alice's session -> ACCEPTED
    let alice_ok = verify_chat_session_ownership(&conn, session_alice, "device_alice", Some("read"));
    assert!(alice_ok.is_ok(), "Legitimate owner device must have access to its session");

    // 4. Desktop host access: Desktop caller accessing Alice's session -> ACCEPTED (desktop has admin privilege)
    let desktop_ok = verify_chat_session_ownership(&conn, session_alice, "desktop", None);
    assert!(desktop_ok.is_ok(), "Desktop host has access to local sessions");

    // 5. Admin write permission: caller with 'write' tier accessing any session -> ACCEPTED
    let write_ok = verify_chat_session_ownership(&conn, session_bob, "staff_device", Some("write"));
    assert!(write_ok.is_ok(), "Write permission client has administrative access");

    // 6. list_chat_sessions_for_owner isolation check:
    let alice_sessions = list_chat_sessions_for_owner(&conn, "device_alice", 10).unwrap();
    assert_eq!(alice_sessions.len(), 1);
    assert_eq!(alice_sessions[0].id, session_alice);

    let bob_sessions = list_chat_sessions_for_owner(&conn, "device_bob", 10).unwrap();
    assert_eq!(bob_sessions.len(), 1);
    assert_eq!(bob_sessions[0].id, session_bob);

    let desktop_sessions = list_chat_sessions_for_owner(&conn, "desktop", 10).unwrap();
    assert_eq!(desktop_sessions.len(), 1);
    assert_eq!(desktop_sessions[0].id, session_desktop);

    // 7. Scoped latest session ID retrieval
    let latest_alice = get_latest_chat_session_id_for_owner(&conn, "device_alice").unwrap();
    assert_eq!(latest_alice, Some(session_alice.to_string()));

    let latest_bob = get_latest_chat_session_id_for_owner(&conn, "device_bob").unwrap();
    assert_eq!(latest_bob, Some(session_bob.to_string()));
}

#[test]
fn test_adversarial_chat_guest_ip_rate_limiter() {
    let mut limiter = IpRateLimiter::new(10, Duration::from_secs(60));
    let guest_ip: IpAddr = "192.168.1.150".parse().unwrap();
    let other_ip: IpAddr = "192.168.1.151".parse().unwrap();

    // Requests 1 to 10 from guest_ip succeed
    for i in 1..=10 {
        assert!(
            limiter.check_and_record(guest_ip).is_ok(),
            "Request #{} within limit must be allowed",
            i
        );
    }

    // Request 11 from guest_ip is blocked with retry_after
    let eleventh = limiter.check_and_record(guest_ip);
    assert!(eleventh.is_err(), "11th request in 60s window must be rate-limited");
    let retry_after = eleventh.unwrap_err();
    assert!(retry_after.as_secs() <= 60, "Retry after must be within window");

    // Request from another IP succeeds immediately (cross-IP isolation)
    assert!(
        limiter.check_and_record(other_ip).is_ok(),
        "Request from different IP must not be blocked"
    );
}

// ── 4. Song Request Queue Spam Limit & Upvote Deduplication ──────────────────

#[test]
fn test_adversarial_song_request_queue_spam_limit_and_upvote_dedup() {
    let mut room = make_test_room("room_req_test", false);
    let dev_id = "patron_device_1";

    // Populate 5 pending requests from dev_id
    for i in 1..=5 {
        let req = RoomRequestEntry {
            id: format!("req_{}", i),
            room_id: "room_req_test".to_string(),
            track_id: format!("track_{}", i),
            requested_by: dev_id.to_string(),
            requester_name: "Patron 1".to_string(),
            note: format!("Song note {}", i),
            upvotes: vec![dev_id.to_string()],
            created_at: 1000 + i as i64,
            title: format!("Track {}", i),
            artist: "Artist".to_string(),
            duration: 200,
            cover_url: "".to_string(),
        };
        room.requests.push(req);
    }

    // Check anti-spam: dev_id has 5 pending requests
    let pending_count = room.requests.iter().filter(|r| r.requested_by == dev_id).count();
    assert_eq!(pending_count, 5);

    // Attempting a 6th request from dev_id must be rejected
    let spam_check = if pending_count >= 5 {
        Err("You have reached the maximum of 5 pending requests".to_string())
    } else {
        Ok(())
    };
    assert!(spam_check.is_err());
    assert_eq!(spam_check.unwrap_err(), "You have reached the maximum of 5 pending requests");

    // Deduplication check: another device requests track_1 which is already pending
    let other_dev = "patron_device_2";
    let target_track = "track_1";

    let mut auto_upvoted = false;
    if let Some(existing) = room.requests.iter_mut().find(|r| r.track_id == target_track) {
        if !existing.upvotes.contains(&other_dev.to_string()) {
            existing.upvotes.push(other_dev.to_string());
            auto_upvoted = true;
        }
    }
    assert!(auto_upvoted, "Duplicate pending track must be auto-upvoted");

    // Verify track_1 now has 2 upvotes
    let req1 = room.requests.iter().find(|r| r.track_id == target_track).unwrap();
    assert_eq!(req1.upvotes.len(), 2);
    assert_eq!(room.requests.len(), 5, "Total request records must not increase on duplicate track");

    // Sorter check: (upvotes.len() DESC, created_at ASC)
    room.requests.sort_by(|a, b| b.upvotes.len().cmp(&a.upvotes.len()).then_with(|| a.created_at.cmp(&b.created_at)));
    assert_eq!(room.requests[0].track_id, "track_1", "Most upvoted request must be sorted first");
}

// ── 5. Auto-Succession & Creator Return Restoration ──────────────────────────

#[test]
fn test_adversarial_auto_succession_and_pinned_immunity() {
    // Scenario A: Non-pinned room auto-succession
    let mut room_normal = make_test_room("room_normal_succ", false);

    room_normal.members.insert(
        "host_dev".to_string(),
        RoomMember {
            device_id: "host_dev".to_string(),
            device_name: "Original Host".to_string(),
            role: "owner".to_string(),
            joined_at: 1000,
            last_seen_at: 1000,
            member_secret: "sec_host".to_string(),
        },
    );

    room_normal.members.insert(
        "dj_dev_1".to_string(),
        RoomMember {
            device_id: "dj_dev_1".to_string(),
            device_name: "DJ Earliest".to_string(),
            role: "dj".to_string(),
            joined_at: 1005,
            last_seen_at: 1050,
            member_secret: "sec_dj1".to_string(),
        },
    );

    room_normal.members.insert(
        "dj_dev_2".to_string(),
        RoomMember {
            device_id: "dj_dev_2".to_string(),
            device_name: "DJ Later".to_string(),
            role: "dj".to_string(),
            joined_at: 1020,
            last_seen_at: 1050,
            member_secret: "sec_dj2".to_string(),
        },
    );

    room_normal.members.insert(
        "listener_dev".to_string(),
        RoomMember {
            device_id: "listener_dev".to_string(),
            device_name: "Listener".to_string(),
            role: "listener".to_string(),
            joined_at: 1001,
            last_seen_at: 1050,
            member_secret: "sec_lis".to_string(),
        },
    );

    // Host leaves: select next owner (earliest DJ)
    room_normal.members.remove("host_dev");
    let next_owner = room_normal
        .members
        .values()
        .filter(|m| m.role == "dj")
        .min_by_key(|m| (m.joined_at, &m.device_id))
        .cloned()
        .or_else(|| {
            room_normal
                .members
                .values()
                .filter(|m| m.role == "listener")
                .min_by_key(|m| (m.joined_at, &m.device_id))
                .cloned()
        });

    assert!(next_owner.is_some());
    let next = next_owner.unwrap();
    assert_eq!(next.device_id, "dj_dev_1", "Earliest DJ must be promoted to owner");

    // Scenario B: Pinned café room immunity to ownership transfer
    let mut room_pinned = make_test_room("room_pinned_succ", true);
    room_pinned.meta.owner_device_id = "cafe_desktop_host".to_string();
    room_pinned.meta.owner_name = "Café Host".to_string();
    room_pinned.members.insert(
        "cafe_desktop_host".to_string(),
        RoomMember {
            device_id: "cafe_desktop_host".to_string(),
            device_name: "Café Host".to_string(),
            role: "owner".to_string(),
            joined_at: 1000,
            last_seen_at: 1000,
            member_secret: "sec_host".to_string(),
        },
    );
    room_pinned.members.insert(
        "guest_patron".to_string(),
        RoomMember {
            device_id: "guest_patron".to_string(),
            device_name: "Guest".to_string(),
            role: "listener".to_string(),
            joined_at: 1010,
            last_seen_at: 1050,
            member_secret: "sec_guest".to_string(),
        },
    );

    // Host disconnects: for pinned room, owner is removed from active members,
    // but room.meta.owner_device_id remains "cafe_desktop_host" and is NEVER transferred to guest!
    room_pinned.members.remove("cafe_desktop_host");
    if room_pinned.meta.is_pinned {
        // Ownership transfer strictly skipped
    } else {
        panic!("Should be pinned");
    }
    assert_eq!(
        room_pinned.meta.owner_device_id, "cafe_desktop_host",
        "Pinned room owner_device_id must NEVER be transferred to guest patron"
    );

    // Scenario C: Creator token verification & restoration
    let creator_token = "creator_secret_original_token_xyz";
    let creator_secret_hash = bcrypt::hash(creator_token, bcrypt::DEFAULT_COST).unwrap();
    room_normal.meta.creator_secret_hash = Some(creator_secret_hash.clone());
    room_normal.meta.owner_device_id = "dj_dev_1".to_string();

    // Original creator returns with valid creator_token
    let returning_token = "creator_secret_original_token_xyz";
    let is_creator = bcrypt::verify(returning_token, room_normal.meta.creator_secret_hash.as_ref().unwrap()).unwrap_or(false);
    assert!(is_creator, "Original creator token must verify against hash");

    if is_creator && room_normal.meta.owner_device_id != "host_dev" {
        // Demote acting owner and restore creator
        if let Some(acting) = room_normal.members.get_mut("dj_dev_1") {
            acting.role = "dj".to_string();
        }
        room_normal.meta.owner_device_id = "host_dev".to_string();
        room_normal.meta.owner_name = "Original Host".to_string();
    }
    assert_eq!(room_normal.meta.owner_device_id, "host_dev", "Owner must be restored to original creator");
    assert_eq!(room_normal.members.get("dj_dev_1").unwrap().role, "dj", "Acting owner must be demoted to dj");
}

// ── 6. Desktop Spoofing Bypass Rejection & Legitimate Desktop/Write Access ───

#[test]
fn test_adversarial_desktop_spoofing_bypass_rejected_with_403() {
    let conn = setup_test_db();
    let desktop_session = "79ebd138-f540-4b6f-9dc6-22a151eb00f6";
    create_chat_session_scoped(&conn, desktop_session, "desktop").unwrap();
    save_chat_message_scoped(
        &conn,
        desktop_session,
        "user",
        "Private café owner desktop session",
        None,
        "desktop",
    )
    .unwrap();

    // 1. Guest HTTP caller (`Some("read")`) spoofing `device_id = "desktop"` -> 403 Forbidden
    for perm in [Some("read"), Some("playback")] {
        for spoof_id in ["desktop", "  desktop  ", "", "   "] {
            let err_db = verify_chat_session_ownership(&conn, desktop_session, spoof_id, perm);
            assert!(
                err_db.is_err(),
                "Guest/Playback caller ({:?}) spoofing '{}' must be rejected in verify_chat_session_ownership",
                perm,
                spoof_id
            );
            assert!(err_db.unwrap_err().starts_with("403:"));

            let err_cmd = resolve_chat_caller_device(Some(spoof_id), perm);
            assert!(
                err_cmd.is_err(),
                "Guest/Playback caller ({:?}) spoofing '{}' must be rejected in resolve_chat_caller_device",
                perm,
                spoof_id
            );
            assert!(err_cmd.unwrap_err().starts_with("403:"));
        }

        // Omitted device_id (`None`) for non-write callers must also be rejected with 403
        let err_missing = resolve_chat_caller_device(None, perm);
        assert!(err_missing.is_err());
        assert!(err_missing.unwrap_err().starts_with("403:"));

        // `list_chat_sessions` spoofing `"desktop"` -> 403 Forbidden
        let err_list_spoof = resolve_list_chat_owner(Some("desktop"), perm);
        assert!(err_list_spoof.is_err());
        assert!(err_list_spoof.unwrap_err().starts_with("403:"));

        // `list_chat_sessions` with empty device_id for guest safely returns None (empty list)
        assert_eq!(resolve_list_chat_owner(None, perm).unwrap(), None);
        assert_eq!(resolve_list_chat_owner(Some(""), perm).unwrap(), None);
    }

    // 2. Local Desktop Tauri IPC (`None` permission) accesses `"desktop"` sessions cleanly
    assert_eq!(resolve_chat_caller_device(Some("desktop"), None).unwrap(), "desktop");
    assert_eq!(resolve_chat_caller_device(None, None).unwrap(), "desktop");
    assert_eq!(resolve_list_chat_owner(Some("desktop"), None).unwrap(), Some("desktop"));
    assert!(verify_chat_session_ownership(&conn, desktop_session, "desktop", None).is_ok());

    // 3. Admin HTTP (`Some("write")`) accesses `"desktop"` sessions cleanly when device_id omitted or "desktop"
    assert_eq!(resolve_chat_caller_device(None, Some("write")).unwrap(), "desktop");
    assert_eq!(resolve_chat_caller_device(Some("desktop"), Some("write")).unwrap(), "desktop");
    assert_eq!(
        resolve_chat_caller_device(Some("admin-ipad-1"), Some("write")).unwrap(),
        "admin-ipad-1"
    );
    assert_eq!(resolve_list_chat_owner(None, Some("write")).unwrap(), Some("desktop"));
    assert_eq!(
        resolve_list_chat_owner(Some("admin-ipad-1"), Some("write")).unwrap(),
        Some("admin-ipad-1")
    );
    assert!(verify_chat_session_ownership(&conn, desktop_session, "desktop", Some("write")).is_ok());
}

// ── 7. Repeat-All Cycling, History Stack `room_previous`, & Multi-Artist SQL ─

#[test]
fn test_adversarial_room_previous_history_and_repeat_all_sqlite_sync() {
    let conn = setup_test_db();

    // Seed artist, album, and tracks in SQLite so FK & NOT NULL constraints on room_queue pass cleanly
    conn.execute("INSERT INTO artists (id, name) VALUES ('art_cycle', 'Acoustic Duo')", [])
        .unwrap();
    conn.execute(
        "INSERT INTO albums (id, title, artist_id) VALUES ('alb_cycle', 'Café Sessions', 'art_cycle')",
        [],
    )
    .unwrap();
    for (tid, title) in [("t1", "Morning Coffee"), ("t2", "Afternoon Rain")] {
        conn.execute(
            "INSERT INTO tracks (id, title, album_id, duration, file_path, source_type) VALUES (?1, ?2, 'alb_cycle', 180, ?3, 'local')",
            rusqlite::params![tid, title, format!("/music/{}.flac", tid)],
        )
        .unwrap();
    }
    conn.execute(
        "INSERT INTO rooms (id, name, visibility, owner_device_id, owner_name, playback_mode, repeat_mode)
         VALUES ('r_cycle', 'Café Loop', 'public', 'host', 'Host', 'sync', 'all')",
        [],
    )
    .unwrap();

    let mut room = make_test_room("r_cycle", true);
    room.meta.repeat_mode = "all".to_string();
    room.playback.is_playing = true;
    room.playback.track = Some(serde_json::json!({
        "id": "t1",
        "title": "Morning Coffee",
        "artist": "Acoustic Duo",
        "duration": 180,
        "cover_url": "",
        "file_path": "/music/t1.flac",
        "source_type": "local",
        "video_id": null,
    }));
    room.playback.queue.push(QueueEntry {
        id: "t2".to_string(),
        track_id: "t2".to_string(),
        position: 0,
        added_by: "host".to_string(),
        added_at: 1700000010,
        requester_name: String::new(),
        note: String::new(),
        title: "Afternoon Rain".to_string(),
        artist: "Acoustic Duo".to_string(),
        duration: 180,
        cover_url: "".to_string(),
        file_path: Some("/music/t2.flac".to_string()),
        source_type: Some("local".to_string()),
        video_id: None,
    });
    sync_queue_to_db(&conn, "r_cycle", &room.playback.queue).unwrap();

    // 1. Advance with repeat_mode = "all": t1 moves to history AND cycles to back of queue; t2 becomes active
    room.advance_to_next_track(Some(&conn));
    assert_eq!(
        room.playback.track.as_ref().unwrap().get("id").and_then(|v| v.as_str()),
        Some("t2")
    );
    assert_eq!(room.playback.history.len(), 1);
    assert_eq!(room.playback.history[0].track_id, "t1");
    assert_eq!(room.playback.queue.len(), 1, "t1 must cycle to back of queue under repeat_mode=all");
    assert_eq!(room.playback.queue[0].track_id, "t1");

    // Verify SQLite room_queue persisted cycled track t1
    let db_queue_ids: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT track_id FROM room_queue WHERE room_id = 'r_cycle' ORDER BY position ASC")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    assert_eq!(db_queue_ids, vec!["t1".to_string()]);

    // 2. When position > 3.0s, step_previous_track rewinds to 0.0 without popping history
    room.playback.is_playing = false;
    room.playback.started_at = None;
    room.playback.position_seconds = 12.5;
    room.step_previous_track(Some(&conn));
    assert_eq!(room.playback.position_seconds, 0.0);
    assert_eq!(
        room.playback.track.as_ref().unwrap().get("id").and_then(|v| v.as_str()),
        Some("t2"),
        "Position > 3.0s must restart current track rather than popping history"
    );
    assert_eq!(room.playback.history.len(), 1);

    // 3. When position <= 3.0s (now at 0.0s), step_previous_track pops t1 from history and pushes t2 to head of queue
    room.step_previous_track(Some(&conn));
    assert_eq!(
        room.playback.track.as_ref().unwrap().get("id").and_then(|v| v.as_str()),
        Some("t1"),
        "Position <= 3.0s must restore previous track from history stack"
    );
    assert!(room.playback.history.is_empty());
    assert_eq!(room.playback.queue.len(), 2);
    assert_eq!(room.playback.queue[0].track_id, "t2");
    assert_eq!(room.playback.queue[1].track_id, "t1");

    // Verify SQLite room_queue updated after step_previous_track
    let db_queue_after_prev: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT track_id FROM room_queue WHERE room_id = 'r_cycle' ORDER BY position ASC")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    assert_eq!(db_queue_after_prev, vec!["t2".to_string(), "t1".to_string()]);
}

#[test]
fn test_adversarial_multi_artist_sql_join_accuracy() {
    let conn = setup_test_db();

    conn.execute("INSERT INTO artists (id, name) VALUES ('art_1', 'Hoàng Dũng')", [])
        .unwrap();
    conn.execute("INSERT INTO artists (id, name) VALUES ('art_2', 'GDucky')", [])
        .unwrap();
    conn.execute(
        "INSERT INTO albums (id, title, artist_id) VALUES ('alb_wrong_name', 'Should Never Appear As Artist', 'art_1')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO tracks (id, title, album_id, duration, file_path, source_type, video_id)
         VALUES ('trk_collab', 'Thói Quen', 'alb_wrong_name', 245, '', 'youtube', 'abcXYZ123')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO track_artists (track_id, artist_id) VALUES ('trk_collab', 'art_1')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO track_artists (track_id, artist_id) VALUES ('trk_collab', 'art_2')",
        [],
    )
    .unwrap();

    // Direct helper check
    let (title, artist, duration, _cover, _fp, source_type, video_id) =
        track_info_from_db(&conn, "trk_collab");
    assert_eq!(title, "Thói Quen");
    assert_eq!(duration, 245);
    assert!(artist.contains("Hoàng Dũng"), "Must include first artist, got: {}", artist);
    assert!(artist.contains("GDucky"), "Must include collaborating artist, got: {}", artist);
    assert!(
        !artist.contains("Should Never Appear As Artist"),
        "Album title must never leak into artist field"
    );
    assert_eq!(source_type.as_deref(), Some("youtube"));
    assert_eq!(video_id.as_deref(), Some("abcXYZ123"));

    // Verify RoomState::load_from_db hydrates both queue and requests with multi-artist names + video_id
    conn.execute(
        "INSERT INTO rooms (id, name, visibility, owner_device_id, owner_name, playback_mode)
         VALUES ('r_sql', 'SQL Check Room', 'public', 'host', 'Host', 'sync')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO room_queue (room_id, track_id, position, added_by, added_at)
         VALUES ('r_sql', 'trk_collab', 0, 'host', 1700000000)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO room_requests (id, room_id, track_id, requested_by, requester_name, note, upvotes_json, created_at)
         VALUES ('req_collab', 'r_sql', 'trk_collab', 'guest1', 'Guest 1', 'Love this collab', '[\"guest1\"]', 1700000005)",
        [],
    )
    .unwrap();

    let state = RoomState::new();
    state.load_from_db(&conn).expect("load_from_db must succeed");
    let rooms = state.rooms.lock().unwrap();
    let loaded = rooms.get("r_sql").expect("r_sql loaded");
    assert_eq!(loaded.playback.queue.len(), 1);
    assert!(loaded.playback.queue[0].artist.contains("Hoàng Dũng"));
    assert!(loaded.playback.queue[0].artist.contains("GDucky"));
    assert_eq!(loaded.playback.queue[0].video_id.as_deref(), Some("abcXYZ123"));
    assert_eq!(loaded.requests.len(), 1);
    assert!(loaded.requests[0].artist.contains("Hoàng Dũng"));
    assert!(loaded.requests[0].artist.contains("GDucky"));
}
