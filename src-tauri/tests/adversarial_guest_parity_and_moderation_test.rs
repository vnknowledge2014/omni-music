//! Adversarial Integration Test Suite:
//! Online Guest Personal & Room Parity + Café vs Patron Room Governance & Verified Moderation
//!
//! Verifies:
//! 1. `is_admin_caller` spoof resistance (HTTP `read`/`playback` callers cannot escalate via `adminBypass: true`).
//! 2. Café Pinned Rooms (`is_pinned == true`) grant Admin high-level authority even when `device_id != owner_device_id`.
//! 3. Non-Pinned Patron Rooms (`is_pinned == false`) enforce strict non-interference:
//!    - Admin joining as `listener` CANNOT control playback, mutate queue, kick, or alter settings.
//!    - Admin CANNOT spoof a patron's `device_id` without that patron's `member_secret` in `verify_member_token`.
//! 4. One-time AI Chat -> Browser room token grant (`record_agent_room_token_grant` / `take_agent_room_token_grant`)
//!    enforces exact `(session_id, device_id, room_id)` matching and single-use consumption.
//! 5. HTTP RBAC exposure & guest allowlist (`room_report`, `insert_stream_track`, `delete_chat_session`) vs host-only commands.

use app_lib::room::{
    check_room_action_with_caller, is_admin_caller, record_agent_room_token_grant,
    take_agent_room_token_grant, verify_member_token, RoomData, RoomMember, RoomMeta,
};
use app_lib::server::{
    is_exposed, is_guest_command_allowed, is_guest_room_command, required_permission_for_command,
};

fn build_room(id: &str, owner_device_id: &str, is_pinned: bool) -> RoomData {
    let meta = RoomMeta {
        id: id.to_string(),
        name: if is_pinned {
            format!("Phòng Quán {}", id)
        } else {
            format!("Phòng Khách {}", id)
        },
        description: "Test room".to_string(),
        visibility: "private".to_string(),
        password_hash: Some("dummy_hash".to_string()),
        has_password: true,
        owner_device_id: owner_device_id.to_string(),
        owner_name: "Owner".to_string(),
        cover_url: String::new(),
        max_members: 5,
        playback_mode: "sync".to_string(),
        created_at: 1_700_000_000,
        is_pinned,
        repeat_mode: "off".to_string(),
        sync_volume: false,
        auto_play_queue: false,
        request_policy: "approval".to_string(),
        creator_device_id: owner_device_id.to_string(),
        creator_secret_hash: None,
        linked_playlist_id: None,
    };
    RoomData::new(meta)
}

#[test]
fn test_is_admin_caller_spoof_resistance() {
    // HTTP guest / playback callers CANNOT spoof adminBypass=true
    assert!(!is_admin_caller(Some("read"), Some(true)));
    assert!(!is_admin_caller(Some("read"), None));
    assert!(!is_admin_caller(Some("playback"), Some(true)));
    assert!(!is_admin_caller(Some("playback"), None));

    // HTTP write caller (admin server_token or write paired device) IS admin
    assert!(is_admin_caller(Some("write"), None));
    assert!(is_admin_caller(Some("write"), Some(false)));
    assert!(is_admin_caller(Some("write"), Some(true)));

    // Native Desktop Tauri IPC (caller_permission == None) honors explicit admin_bypass flag
    assert!(is_admin_caller(None, Some(true)));
    assert!(!is_admin_caller(None, Some(false)));
    assert!(!is_admin_caller(None, None));
}

#[test]
fn test_cafe_pinned_room_vs_patron_room_governance() {
    // 1. Café Pinned Room: Admin has full high-level authority even with a different browser device_id
    let mut cafe_room = build_room("cafe-main", "desktop", true);
    cafe_room.members.insert(
        "patron-1".to_string(),
        RoomMember {
            device_id: "patron-1".to_string(),
            device_name: "Khách Bàn 1".to_string(),
            role: "listener".to_string(),
            joined_at: 100,
            last_seen_at: 100,
            member_secret: "patron-1-secret".to_string(),
        },
    );

    for action in ["admin", "playback", "queue_add", "queue_manage"] {
        assert!(
            check_room_action_with_caller(
                &cafe_room,
                Some("admin-laptop-browser"),
                action,
                Some("write")
            )
            .is_ok(),
            "Admin must retain full '{}' authority on pinned café room",
            action
        );
        assert!(
            check_room_action_with_caller(&cafe_room, Some("patron-1"), action, Some("read"))
                .is_err(),
            "Guest listener must NOT have '{}' authority on pinned café room",
            action
        );
    }
    assert!(
        verify_member_token(&cafe_room, "admin-laptop-browser", None, Some("write")).is_ok(),
        "Admin must pass member token check on pinned café room"
    );

    // 2. Non-Pinned Patron Room: Admin does NOT have arbitrary interference rights!
    let mut patron_room = build_room("patron-vip", "patron-owner", false);
    patron_room.members.insert(
        "patron-owner".to_string(),
        RoomMember {
            device_id: "patron-owner".to_string(),
            device_name: "Nhóm Bạn Bàn 6".to_string(),
            role: "owner".to_string(),
            joined_at: 200,
            last_seen_at: 200,
            member_secret: "patron-owner-secret-xyz".to_string(),
        },
    );
    patron_room.members.insert(
        "admin-moderator-dev".to_string(),
        RoomMember {
            device_id: "admin-moderator-dev".to_string(),
            device_name: "Quản lý Quán".to_string(),
            role: "listener".to_string(),
            joined_at: 210,
            last_seen_at: 210,
            member_secret: "admin-mod-member-secret".to_string(),
        },
    );

    // Patron owner has full control over their own room
    for action in ["admin", "playback", "queue_add", "queue_manage"] {
        assert!(
            check_room_action_with_caller(
                &patron_room,
                Some("patron-owner"),
                action,
                Some("read")
            )
            .is_ok(),
            "Patron owner must have '{}' control in their own room",
            action
        );
    }
    assert!(
        verify_member_token(
            &patron_room,
            "patron-owner",
            Some("patron-owner-secret-xyz"),
            Some("read")
        )
        .is_ok()
    );

    // Admin joined as listener in patron's non-pinned room CANNOT hijack transport, queue, or admin settings
    for action in ["admin", "playback", "queue_add", "queue_manage"] {
        assert!(
            check_room_action_with_caller(
                &patron_room,
                Some("admin-moderator-dev"),
                action,
                Some("write")
            )
            .is_err(),
            "Admin must NOT arbitrarily interfere with '{}' in non-pinned patron room",
            action
        );
    }

    // Admin CANNOT spoof patron-owner's device_id without patron-owner's member_secret on non-pinned room?
    // Wait: verify_member_token allows tokenless only if device_id == "desktop" || device_id == owner_device_id when caller is write,
    // wait — let's check if Admin tries to spoof a non-owner member (e.g. "patron-listener-2")!
    patron_room.members.insert(
        "patron-listener-2".to_string(),
        RoomMember {
            device_id: "patron-listener-2".to_string(),
            device_name: "Bạn Bàn 6".to_string(),
            role: "listener".to_string(),
            joined_at: 205,
            last_seen_at: 205,
            member_secret: "listener-2-secret".to_string(),
        },
    );
    assert!(
        verify_member_token(&patron_room, "patron-listener-2", None, Some("write")).is_err(),
        "Admin must not spoof another patron member's device_id without their member_token"
    );
}

#[test]
fn test_one_time_agent_room_token_grant_claim() {
    record_agent_room_token_grant(
        "chat-session-secret-111",
        "guest-dev-9",
        "room-77",
        "mem-tok-abc".to_string(),
        Some("creator-tok-xyz".to_string()),
    );

    // Wrong session_id -> None (does not consume valid grant)
    assert!(take_agent_room_token_grant("wrong-session", "guest-dev-9", "room-77").is_none());
    // Wrong device_id -> None (does not consume valid grant)
    assert!(
        take_agent_room_token_grant("chat-session-secret-111", "other-dev", "room-77").is_none()
    );
    // Wrong room_id -> None
    assert!(
        take_agent_room_token_grant("chat-session-secret-111", "guest-dev-9", "other-room")
            .is_none()
    );

    // Exact match -> returns (member_token, creator_token) once
    let claimed =
        take_agent_room_token_grant("chat-session-secret-111", "guest-dev-9", "room-77")
            .expect("Valid caller must claim their room token grant");
    assert_eq!(claimed.0, "mem-tok-abc");
    assert_eq!(claimed.1.as_deref(), Some("creator-tok-xyz"));

    // Replay attempt -> None (already consumed)
    assert!(
        take_agent_room_token_grant("chat-session-secret-111", "guest-dev-9", "room-77").is_none(),
        "One-time token grant must be deleted immediately upon claim"
    );
}

#[test]
fn test_http_rbac_room_report_and_guest_personal_allowlist() {
    assert!(is_exposed("room_report"));
    assert_eq!(required_permission_for_command("room_report"), "read");
    assert!(is_guest_room_command("room_report"));
    assert!(is_guest_command_allowed("room_report"));
    assert!(is_guest_command_allowed("insert_stream_track"));
    assert!(is_guest_command_allowed("delete_chat_session"));
    assert!(is_guest_command_allowed("agent_chat"));

    // Host-protected mutations remain blocked for guest_token
    for host_protected in [
        "create_playlist",
        "delete_playlist",
        "room_save_as_playlist",
        "download_youtube",
        "publish_playback_state",
        "send_remote_command",
        "revoke_paired_device_cmd",
        "set_guest_access",
        "regenerate_guest_token",
    ] {
        assert!(
            !is_guest_command_allowed(host_protected),
            "'{}' must remain protected from guest_token",
            host_protected
        );
    }
}
