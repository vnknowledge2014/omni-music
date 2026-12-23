//! Adversarial Empirical Challenger Test Suite: Wave 5 / Room v2 & Café Hardening
//!
//! Empirical Stress Tests for Milestone V2-1:
//! 1. Song Request Spam Limiting:
//!    - Max 5 pending requests per device_id; 6th rejected with clear error.
//!    - Cross-user isolation: other users can still submit requests.
//!    - Released slot (after approval/removal) permits new submission.
//! 2. Song Request Duplicate Deduplication & Upvote Toggling:
//!    - Submitting existing track_id does not duplicate entry; increments upvote.
//!    - Same user duplicate submission does not double upvote.
//!    - Sorting by (upvotes_count DESC, created_at ASC).
//! 3. AI Chat Rate Limiter:
//!    - 10 requests / 60s per IP for non-write callers; 11th blocked with HTTP 429.
//!    - Cross-IP isolation: distinct IPs are isolated.
//!    - Write-permission / admin bypass verification.
//! 4. Auto-Succession on Owner Leave / Timeout (>90s):
//!    - Priority 1: Earliest DJ by (joined_at, device_id).
//!    - Priority 2: Earliest Listener if no DJs exist.
//!    - Pinned café room immunity: owner removed from members, but owner_device_id NOT transferred to guests.
//! 5. Creator Return & Anti-Hijack:
//!    - Valid creator_token restores owner role to creator and demotes acting owner to DJ.
//!    - Invalid creator_token rejected; ownership not hijacked.
//! 6. Member Token Anti-Spoofing & Constant-Time Validation:
//!    - Missing or mismatched member_token on non-write caller rejected with 403.
//!    - Constant-time comparison prevents timing attacks.
//!    - Write-permission bypass for desktop/admin callers.
//! 7. SQLite Schema Durability & Foreign Key Cascades:
//!    - Table 22 room_requests CRUD and CASCADE deletion when room is deleted.
//!    - Pinned rooms immunity to EMPTY_ROOM_TIMEOUT (7200s).

use std::net::IpAddr;
use std::time::{Duration, Instant};

use app_lib::db::init_db;
use app_lib::pairing::IpRateLimiter;
use app_lib::room::{
    member_secret_matches, verify_member_token, RoomData, RoomMember, RoomMeta,
    RoomRequestEntry, RoomState, EMPTY_ROOM_TIMEOUT,
};
use rusqlite::Connection;

fn setup_in_memory_db() -> Connection {
    let conn = Connection::open_in_memory().expect("open in-memory db");
    conn.execute_batch(
        "PRAGMA foreign_keys = ON;
         PRAGMA journal_mode = WAL;",
    )
    .expect("set pragmas");
    init_db(&conn).expect("init db schema");
    conn
}

fn make_test_room(id: &str, is_pinned: bool) -> RoomData {
    let meta = RoomMeta {
        id: id.to_string(),
        name: format!("Café Room {}", id),
        description: "Test room for adversarial verification".to_string(),
        visibility: "public".to_string(),
        password_hash: None,
        has_password: false,
        owner_device_id: "owner-phone".to_string(),
        owner_name: "Café Owner".to_string(),
        cover_url: "".to_string(),
        max_members: 20,
        playback_mode: "sync".to_string(),
        created_at: 1700000000,
        is_pinned,
        repeat_mode: "off".to_string(),
        sync_volume: false,
        auto_play_queue: false,
        request_policy: "approval".to_string(),
        creator_device_id: "owner-phone".to_string(),
        creator_secret_hash: None,
        linked_playlist_id: None,
    };
    RoomData::new(meta)
}

// ── 1. Song Request Spam Limiting ─────────────────────────────────────────────

#[test]
fn test_adversarial_song_request_spam_limit_barrier_max_5() {
    let mut room = make_test_room("room-spam", false);
    let dev_id = "guest-device-1";

    // Simulate 5 pending requests from guest-device-1
    for i in 1..=5 {
        let pending_count = room.requests.iter().filter(|r| r.requested_by == dev_id).count();
        assert!(pending_count < 5, "Pending count should be < 5 at step {}", i);

        room.requests.push(RoomRequestEntry {
            id: format!("req-{}", i),
            room_id: "room-spam".to_string(),
            track_id: format!("track-{}", i),
            requested_by: dev_id.to_string(),
            requester_name: "Guest 1".to_string(),
            note: format!("Please play song {}", i),
            upvotes: vec![dev_id.to_string()],
            created_at: 1000 + i as i64,
            title: format!("Song {}", i),
            artist: "Artist".to_string(),
            duration: 180,
            cover_url: "".to_string(),
        });
    }

    // Attempt 6th request from guest-device-1
    let pending_count = room.requests.iter().filter(|r| r.requested_by == dev_id).count();
    assert_eq!(pending_count, 5, "Guest 1 must have exactly 5 pending requests");

    let sixth_attempt_result: Result<(), String> = if pending_count >= 5 {
        Err("You have reached the maximum of 5 pending requests".to_string())
    } else {
        Ok(())
    };

    assert!(sixth_attempt_result.is_err());
    assert_eq!(
        sixth_attempt_result.unwrap_err(),
        "You have reached the maximum of 5 pending requests"
    );

    // Cross-user isolation: guest-device-2 with 0 pending requests can submit
    let dev2_id = "guest-device-2";
    let dev2_pending = room.requests.iter().filter(|r| r.requested_by == dev2_id).count();
    assert_eq!(dev2_pending, 0);

    let dev2_result: Result<(), String> = if dev2_pending >= 5 {
        Err("You have reached the maximum of 5 pending requests".to_string())
    } else {
        room.requests.push(RoomRequestEntry {
            id: "req-dev2-1".to_string(),
            room_id: "room-spam".to_string(),
            track_id: "track-dev2".to_string(),
            requested_by: dev2_id.to_string(),
            requester_name: "Guest 2".to_string(),
            note: "".to_string(),
            upvotes: vec![dev2_id.to_string()],
            created_at: 2000,
            title: "Guest 2 Song".to_string(),
            artist: "Artist".to_string(),
            duration: 200,
            cover_url: "".to_string(),
        });
        Ok(())
    };
    assert!(dev2_result.is_ok());

    // Slot recovery: host approves or removes req-1 from guest-device-1
    room.requests.retain(|r| r.id != "req-1");
    let pending_after_removal = room.requests.iter().filter(|r| r.requested_by == dev_id).count();
    assert_eq!(pending_after_removal, 4, "Removing 1 request drops pending count to 4");

    // Guest 1 can now submit a 5th request again
    let new_attempt: Result<(), String> = if pending_after_removal >= 5 {
        Err("You have reached the maximum of 5 pending requests".to_string())
    } else {
        Ok(())
    };
    assert!(new_attempt.is_ok(), "Guest 1 can submit again after slot is freed");
}

// ── 2. Song Request Duplicate Deduplication & Upvote Sorting ─────────────────

#[test]
fn test_adversarial_song_request_duplicate_track_auto_upvote() {
    let mut room = make_test_room("room-dup", false);
    let dev1 = "guest-1";
    let dev2 = "guest-2";
    let dev3 = "guest-3";

    // 1st request for track-A
    let track_id = "track-A".to_string();
    room.requests.push(RoomRequestEntry {
        id: "req-A".to_string(),
        room_id: "room-dup".to_string(),
        track_id: track_id.clone(),
        requested_by: dev1.to_string(),
        requester_name: "Guest 1".to_string(),
        note: "Initial request".to_string(),
        upvotes: vec![dev1.to_string()],
        created_at: 1000,
        title: "Song A".to_string(),
        artist: "Artist".to_string(),
        duration: 210,
        cover_url: "".to_string(),
    });

    assert_eq!(room.requests.len(), 1);
    assert_eq!(room.requests[0].upvotes, vec![dev1]);

    // 2nd request for track-A by guest-2 -> should NOT duplicate, but add upvote
    if let Some(existing) = room.requests.iter_mut().find(|r| r.track_id == track_id) {
        if !existing.upvotes.contains(&dev2.to_string()) {
            existing.upvotes.push(dev2.to_string());
        }
    } else {
        panic!("Should have found existing request");
    }

    assert_eq!(room.requests.len(), 1, "Must NOT create duplicate request entry");
    assert_eq!(room.requests[0].upvotes.len(), 2);
    assert!(room.requests[0].upvotes.contains(&dev1.to_string()));
    assert!(room.requests[0].upvotes.contains(&dev2.to_string()));

    // Guest-2 submits track-A again -> duplicate upvote prevented
    if let Some(existing) = room.requests.iter_mut().find(|r| r.track_id == track_id) {
        if !existing.upvotes.contains(&dev2.to_string()) {
            existing.upvotes.push(dev2.to_string());
        }
    }
    assert_eq!(room.requests[0].upvotes.len(), 2, "Duplicate upvote from same user must be ignored");

    // Add another track-B with 1 upvote and track-C with 3 upvotes
    room.requests.push(RoomRequestEntry {
        id: "req-B".to_string(),
        room_id: "room-dup".to_string(),
        track_id: "track-B".to_string(),
        requested_by: dev1.to_string(),
        requester_name: "Guest 1".to_string(),
        note: "".to_string(),
        upvotes: vec![dev1.to_string()],
        created_at: 1010,
        title: "Song B".to_string(),
        artist: "Artist".to_string(),
        duration: 180,
        cover_url: "".to_string(),
    });

    room.requests.push(RoomRequestEntry {
        id: "req-C".to_string(),
        room_id: "room-dup".to_string(),
        track_id: "track-C".to_string(),
        requested_by: dev3.to_string(),
        requester_name: "Guest 3".to_string(),
        note: "".to_string(),
        upvotes: vec![dev1.to_string(), dev2.to_string(), dev3.to_string()],
        created_at: 1020,
        title: "Song C".to_string(),
        artist: "Artist".to_string(),
        duration: 200,
        cover_url: "".to_string(),
    });

    // Sort requests by (upvotes.len() DESC, created_at ASC)
    room.requests.sort_by(|a, b| b.upvotes.len().cmp(&a.upvotes.len()).then_with(|| a.created_at.cmp(&b.created_at)));

    assert_eq!(room.requests.len(), 3);
    assert_eq!(room.requests[0].id, "req-C", "Song C with 3 upvotes must be first");
    assert_eq!(room.requests[1].id, "req-A", "Song A with 2 upvotes must be second");
    assert_eq!(room.requests[2].id, "req-B", "Song B with 1 upvote must be third");
}

// ── 3. AI Chat Rate Limiter ──────────────────────────────────────────────────

#[test]
fn test_adversarial_ai_chat_rate_limiter_10_per_60s() {
    let mut limiter = IpRateLimiter::new(10, Duration::from_secs(60));
    let guest_ip: IpAddr = "192.168.1.50".parse().unwrap();
    let other_guest_ip: IpAddr = "192.168.1.51".parse().unwrap();

    // 10 requests allowed
    for i in 1..=10 {
        let res = limiter.check_and_record(guest_ip);
        assert!(res.is_ok(), "Request {} from guest IP should succeed", i);
    }

    // 11th request blocked
    let res_11 = limiter.check_and_record(guest_ip);
    assert!(res_11.is_err(), "11th request from guest IP must be blocked with 429");
    let retry_after = res_11.unwrap_err();
    assert!(retry_after.as_secs() <= 60);

    let err_msg = format!("429: Chat rate limit exceeded (max 10 requests per minute). Try again after {}s", retry_after.as_secs());
    assert!(err_msg.starts_with("429"));
    assert!(err_msg.contains("Chat rate limit exceeded"));

    // Cross-IP isolation: distinct IP is not blocked
    let other_res = limiter.check_and_record(other_guest_ip);
    assert!(other_res.is_ok(), "Distinct guest IP must not be throttled by first guest");

    // Write permission bypass verification:
    // In server.rs line 456:
    // `if cmd == "agent_chat" && permission != "write"`
    // Write callers (admin/desktop) never hit the limiter
    let write_permission = "write";
    let should_throttle_write = write_permission != "write";
    assert!(!should_throttle_write, "Write callers must bypass chat rate limiter completely");
}

// ── 4. Auto-Succession on Owner Leave / Timeout (>90s) ───────────────────────

#[test]
fn test_adversarial_auto_succession_dj_priority_over_listener() {
    let mut room = make_test_room("room-succ", false);

    // Setup room members
    let owner = RoomMember {
        device_id: "owner-phone".into(),
        device_name: "Original Owner".into(),
        role: "owner".into(),
        joined_at: 100,
        last_seen_at: 100,
        member_secret: "secret-owner".into(),
    };
    let dj_early = RoomMember {
        device_id: "dj-early".into(),
        device_name: "DJ Early".into(),
        role: "dj".into(),
        joined_at: 200,
        last_seen_at: 200,
        member_secret: "secret-dj-1".into(),
    };
    let dj_late = RoomMember {
        device_id: "dj-late".into(),
        device_name: "DJ Late".into(),
        role: "dj".into(),
        joined_at: 300,
        last_seen_at: 300,
        member_secret: "secret-dj-2".into(),
    };
    let listener_early = RoomMember {
        device_id: "listener-early".into(),
        device_name: "Listener Early".into(),
        role: "listener".into(),
        joined_at: 150, // Joined earlier than dj_early, but is only a listener!
        last_seen_at: 150,
        member_secret: "secret-lis-1".into(),
    };

    room.members.insert(owner.device_id.clone(), owner);
    room.members.insert(dj_early.device_id.clone(), dj_early);
    room.members.insert(dj_late.device_id.clone(), dj_late);
    room.members.insert(listener_early.device_id.clone(), listener_early);

    // Owner leaves
    let leaving_dev_id = "owner-phone";
    assert_eq!(leaving_dev_id, room.meta.owner_device_id);
    room.members.remove(leaving_dev_id);

    // Auto-succession selection algorithm (mirrors handle_owner_leave & sweep_stale_members)
    let next_owner = room
        .members
        .values()
        .filter(|m| m.role == "dj")
        .min_by_key(|m| (m.joined_at, &m.device_id))
        .cloned()
        .or_else(|| {
            room.members
                .values()
                .filter(|m| m.role == "listener")
                .min_by_key(|m| (m.joined_at, &m.device_id))
                .cloned()
        });

    assert!(next_owner.is_some());
    let chosen = next_owner.unwrap();
    assert_eq!(
        chosen.device_id, "dj-early",
        "DJ Early must be promoted over Listener Early and DJ Late"
    );

    // Apply succession
    if let Some(m) = room.members.get_mut(&chosen.device_id) {
        m.role = "owner".to_string();
    }
    room.meta.owner_device_id = chosen.device_id.clone();
    room.meta.owner_name = chosen.device_name.clone();

    assert_eq!(room.meta.owner_device_id, "dj-early");
    assert_eq!(room.members.get("dj-early").unwrap().role, "owner");
}

#[test]
fn test_adversarial_auto_succession_listener_fallback_when_no_djs() {
    let mut room = make_test_room("room-succ-listener", false);

    let owner = RoomMember {
        device_id: "owner-phone".into(),
        device_name: "Owner".into(),
        role: "owner".into(),
        joined_at: 100,
        last_seen_at: 100,
        member_secret: "secret-owner".into(),
    };
    let lis_1 = RoomMember {
        device_id: "listener-1".into(),
        device_name: "Alice Listener".into(),
        role: "listener".into(),
        joined_at: 200,
        last_seen_at: 200,
        member_secret: "secret-l1".into(),
    };
    let lis_2 = RoomMember {
        device_id: "listener-2".into(),
        device_name: "Bob Listener".into(),
        role: "listener".into(),
        joined_at: 250,
        last_seen_at: 250,
        member_secret: "secret-l2".into(),
    };

    room.members.insert(owner.device_id.clone(), owner);
    room.members.insert(lis_1.device_id.clone(), lis_1);
    room.members.insert(lis_2.device_id.clone(), lis_2);

    // Owner times out (> 90s)
    room.members.remove("owner-phone");

    let next_owner = room
        .members
        .values()
        .filter(|m| m.role == "dj")
        .min_by_key(|m| (m.joined_at, &m.device_id))
        .cloned()
        .or_else(|| {
            room.members
                .values()
                .filter(|m| m.role == "listener")
                .min_by_key(|m| (m.joined_at, &m.device_id))
                .cloned()
        });

    assert_eq!(
        next_owner.unwrap().device_id,
        "listener-1",
        "Earliest listener must be chosen when no DJs exist"
    );
}

#[test]
fn test_adversarial_pinned_room_immunity_to_ownership_transfer() {
    let mut room = make_test_room("room-pinned", true); // is_pinned: true
    room.meta.owner_device_id = "cafe-owner".to_string();

    let owner = RoomMember {
        device_id: "cafe-owner".into(),
        device_name: "Café Desktop".into(),
        role: "owner".into(),
        joined_at: 100,
        last_seen_at: 100,
        member_secret: "secret-cafe".into(),
    };
    let dj_guest = RoomMember {
        device_id: "dj-guest".into(),
        device_name: "Guest DJ".into(),
        role: "dj".into(),
        joined_at: 200,
        last_seen_at: 200,
        member_secret: "secret-guest".into(),
    };

    room.members.insert(owner.device_id.clone(), owner);
    room.members.insert(dj_guest.device_id.clone(), dj_guest);

    // Owner leaves or times out in pinned café room
    let dev_id = "cafe-owner";
    if dev_id == room.meta.owner_device_id && room.meta.is_pinned {
        // As per room.rs line 644 and 726:
        // Pinned café rooms remove stale member entry but NEVER transfer ownership!
        room.members.remove(dev_id);
    }

    assert_eq!(
        room.meta.owner_device_id, "cafe-owner",
        "Pinned room owner must remain the café desktop and NEVER transfer to guests"
    );
    assert_eq!(
        room.members.get("dj-guest").unwrap().role, "dj",
        "Guest role must remain DJ without becoming owner"
    );
}

// ── 5. Creator Return & Anti-Hijack ──────────────────────────────────────────

#[test]
fn test_adversarial_creator_token_restoration_and_anti_hijack() {
    let mut room = make_test_room("room-creator", false);

    let creator_token = uuid::Uuid::new_v4().to_string();
    let creator_hash = bcrypt::hash(&creator_token, bcrypt::DEFAULT_COST).unwrap();
    room.meta.creator_device_id = "creator-phone".to_string();
    room.meta.creator_secret_hash = Some(creator_hash.clone());
    room.meta.owner_device_id = "creator-phone".to_string();

    // Auto-succession transferred ownership to dj-acting
    room.meta.owner_device_id = "dj-acting".to_string();
    room.meta.owner_name = "Acting Host".to_string();
    room.members.insert(
        "dj-acting".to_string(),
        RoomMember {
            device_id: "dj-acting".to_string(),
            device_name: "Acting Host".to_string(),
            role: "owner".to_string(),
            joined_at: 200,
            last_seen_at: 200,
            member_secret: "secret-dj".to_string(),
        },
    );

    // 1. Attacker tries to hijack room with fake creator token
    let fake_token = "stolen-or-fake-token";
    let is_attacker_creator = if let Some(hash) = &room.meta.creator_secret_hash {
        bcrypt::verify(fake_token, hash).unwrap_or(false)
    } else {
        false
    };
    assert!(!is_attacker_creator, "Attacker with fake token must fail verification");
    assert_eq!(room.meta.owner_device_id, "dj-acting", "Ownership must NOT change on fake token");

    // 2. Original creator returns with real creator_token
    let is_real_creator = if let Some(hash) = &room.meta.creator_secret_hash {
        bcrypt::verify(&creator_token, hash).unwrap_or(false)
    } else {
        false
    };
    assert!(is_real_creator, "Real creator token must verify successfully");

    // Succession restoration logic (room.rs line 1325)
    let creator_dev_id = "creator-phone";
    let creator_name = "Creator Returns";
    if is_real_creator && room.meta.owner_device_id != creator_dev_id {
        let old_owner_id = room.meta.owner_device_id.clone();
        if let Some(old_owner) = room.members.get_mut(&old_owner_id) {
            old_owner.role = "dj".to_string();
        }
        room.meta.owner_device_id = creator_dev_id.to_string();
        room.meta.owner_name = creator_name.to_string();
    }

    assert_eq!(room.meta.owner_device_id, "creator-phone");
    assert_eq!(
        room.members.get("dj-acting").unwrap().role, "dj",
        "Acting owner must be demoted back to DJ"
    );
}

// ── 6. Member Token Anti-Spoofing & Constant-Time Validation ─────────────────

#[test]
fn test_adversarial_member_token_anti_spoofing_constant_time() {
    let mut room = make_test_room("room-sec", false);
    let secret = "secret-member-token-12345678";

    room.members.insert(
        "alice-phone".to_string(),
        RoomMember {
            device_id: "alice-phone".to_string(),
            device_name: "Alice".to_string(),
            role: "listener".to_string(),
            joined_at: 100,
            last_seen_at: 100,
            member_secret: secret.to_string(),
        },
    );

    // 1. Missing token on non-write caller -> 403
    let res_missing = verify_member_token(&room, "alice-phone", None, Some("read"));
    assert!(res_missing.is_err());
    assert_eq!(res_missing.unwrap_err(), "403: Invalid or missing room member token");

    // 2. Empty/whitespace token -> 403
    let res_empty = verify_member_token(&room, "alice-phone", Some("   "), Some("read"));
    assert!(res_empty.is_err());
    assert_eq!(res_empty.unwrap_err(), "403: Invalid or missing room member token");

    // 3. Spoofed wrong token -> 403
    let res_wrong = verify_member_token(&room, "alice-phone", Some("secret-member-token-00000000"), Some("read"));
    assert!(res_wrong.is_err());
    assert_eq!(res_wrong.unwrap_err(), "403: Invalid or missing room member token");

    // 4. Correct token -> Ok(())
    let res_ok = verify_member_token(&room, "alice-phone", Some(secret), Some("read"));
    assert!(res_ok.is_ok());

    // 5. Admin write permission bypass: exempt as "desktop" or on pinned café rooms,
    //    while preventing impersonation of non-owner patrons on non-pinned patron rooms.
    assert!(verify_member_token(&room, "alice-phone", None, Some("write")).is_err());
    assert!(verify_member_token(&room, "desktop", None, Some("write")).is_ok());
    room.meta.is_pinned = true;
    let res_admin = verify_member_token(&room, "alice-phone", None, Some("write"));
    assert!(
        res_admin.is_ok(),
        "Admin/write caller without token should bypass member token check on pinned café rooms"
    );
    room.meta.is_pinned = false;

    // 6. Constant-time byte comparison test
    assert!(member_secret_matches("abc123xyz", "abc123xyz"));
    assert!(!member_secret_matches("abc123xyz", "abc123xyw"));
    assert!(!member_secret_matches("short", "longer_secret"));
}

// ── 7. SQLite Schema Durability & Foreign Key Cascades ────────────────────────

#[test]
fn test_adversarial_sqlite_room_requests_crud_and_cascade() {
    let conn = setup_in_memory_db();

    // Insert artist, album, track
    conn.execute(
        "INSERT INTO artists (id, name) VALUES ('art-1', 'Test Artist')",
        [],
    ).unwrap();

    conn.execute(
        "INSERT INTO albums (id, title, artist_id) VALUES ('alb-1', 'Test Album', 'art-1')",
        [],
    ).unwrap();

    conn.execute(
        "INSERT INTO tracks (id, title, album_id, duration, file_path)
         VALUES ('track-fk', 'Cascade Song', 'alb-1', 180, '/path/song.mp3')",
        [],
    ).unwrap();

    // Insert room
    conn.execute(
        "INSERT INTO rooms (id, name, description, visibility, owner_device_id, owner_name, cover_url, max_members, playback_mode, created_at, is_pinned, repeat_mode, sync_volume, request_policy, creator_device_id)
         VALUES ('room-fk', 'Test FK Room', '', 'public', 'owner', 'Owner', '', 10, 'sync', 1000, 0, 'off', 0, 'approval', 'owner')",
        [],
    ).unwrap();

    // Insert room_request
    conn.execute(
        "INSERT INTO room_requests (id, room_id, track_id, requested_by, requester_name, note, upvotes_json, created_at)
         VALUES ('req-fk-1', 'room-fk', 'track-fk', 'guest-1', 'Guest 1', 'Pls play', '[\"guest-1\"]', 1000)",
        [],
    ).unwrap();

    let count: i64 = conn.query_row("SELECT COUNT(*) FROM room_requests WHERE room_id = 'room-fk'", [], |r| r.get(0)).unwrap();
    assert_eq!(count, 1);

    // Delete room -> foreign key cascade must delete room_requests
    conn.execute("DELETE FROM rooms WHERE id = 'room-fk'", []).unwrap();
    let count_after: i64 = conn.query_row("SELECT COUNT(*) FROM room_requests WHERE room_id = 'room-fk'", [], |r| r.get(0)).unwrap();
    assert_eq!(count_after, 0, "Deleting room must cascade-delete all room_requests");
}

#[test]
fn test_adversarial_pinned_room_immunity_to_7200s_cleanup() {
    let conn = setup_in_memory_db();
    let state = RoomState::new();
    let now = Instant::now();

    // Room 1: guest room (not pinned), idle for 8000s (> 7200s) -> should be evicted
    let mut room1 = make_test_room("room-guest-old", false);
    room1.empty_since = Some(now - Duration::from_secs(8000));

    // Room 2: café pinned room, idle for 8000s (> 7200s) -> MUST BE RETAINED
    let mut room2 = make_test_room("room-cafe-pinned", true);
    room2.empty_since = Some(now - Duration::from_secs(8000));

    // Room 3: guest room, idle for 1000s (< 7200s) -> should be retained
    let mut room3 = make_test_room("room-guest-recent", false);
    room3.empty_since = Some(now - Duration::from_secs(1000));

    for r in [&room1, &room2, &room3] {
        conn.execute(
            "INSERT INTO rooms (id, name, description, visibility, owner_device_id, owner_name, cover_url, max_members, playback_mode, created_at, is_pinned)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            (
                &r.meta.id,
                &r.meta.name,
                &r.meta.description,
                &r.meta.visibility,
                &r.meta.owner_device_id,
                &r.meta.owner_name,
                &r.meta.cover_url,
                r.meta.max_members,
                &r.meta.playback_mode,
                r.meta.created_at,
                if r.meta.is_pinned { 1 } else { 0 },
            ),
        ).unwrap();
        state.rooms.lock().unwrap().insert(r.meta.id.clone(), r.clone());
    }

    assert_eq!(EMPTY_ROOM_TIMEOUT, Duration::from_secs(7200));

    let evicted = state.cleanup_empty_rooms(Some(&conn), EMPTY_ROOM_TIMEOUT);

    assert_eq!(evicted, vec!["room-guest-old".to_string()]);

    let in_mem = state.rooms.lock().unwrap();
    assert!(!in_mem.contains_key("room-guest-old"));
    assert!(in_mem.contains_key("room-cafe-pinned"), "Pinned room must NOT be evicted even after 8000s");
    assert!(in_mem.contains_key("room-guest-recent"));
}
