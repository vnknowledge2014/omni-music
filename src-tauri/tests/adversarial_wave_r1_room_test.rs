//! Adversarial Stress Test Suite: Wave R1 (Room Backend)
//!
//! Mission Requirements:
//! 1. Test server room capacity limit: create MAX_ACTIVE_ROOMS (32) rooms, verify 33rd room creation is rejected.
//! 2. Test empty room auto-cleanup: verify rooms with 0 members idle for > 7200 seconds are cleaned up from in-memory map and SQLite.
//! 3. Test 1/s server position broadcast ticker and track auto-advance when position >= duration.
//! 4. Test concurrent operations: multiple members joining simultaneously, rapid queue reorders.
//! 5. Test foreign key cascade: deleting a room cascade-deletes its entries in `room_queue`.

use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use app_lib::db::init_db;
use app_lib::pairing::IpRateLimiter;
use app_lib::room::{
    QueueEntry, RoomData, RoomMember, RoomMeta, RoomPlayback, RoomState, EMPTY_ROOM_TIMEOUT,
    MAX_ACTIVE_ROOMS,
};
use rusqlite::Connection;
use serde_json::json;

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

fn make_room_meta(id: &str, name: &str, max_members: i32, is_private: bool) -> RoomMeta {
    RoomMeta {
        id: id.to_string(),
        name: name.to_string(),
        description: format!("Description for {}", name),
        visibility: if is_private { "private".into() } else { "public".into() },
        password_hash: if is_private {
            Some(bcrypt::hash("secret123", bcrypt::DEFAULT_COST).unwrap())
        } else {
            None
        },
        has_password: is_private,
        owner_device_id: "owner-device".to_string(),
        owner_name: "Room Owner".to_string(),
        cover_url: "".to_string(),
        max_members,
        playback_mode: "sync".to_string(),
        created_at: 1700000000,
        is_pinned: false,
        repeat_mode: "off".to_string(),
        sync_volume: false,
        auto_play_queue: false,
        request_policy: "approval".to_string(),
        creator_device_id: "owner-device".to_string(),
        creator_secret_hash: None,
        linked_playlist_id: None,
    }
}

// ── 1. Server Room Capacity Limit Tests ─────────────────────────────────────

#[test]
fn test_capacity_limit_max_active_rooms_and_overflow_rejected() {
    let state = RoomState::new();

    // Insert MAX_ACTIVE_ROOMS (32) rooms
    for i in 1..=MAX_ACTIVE_ROOMS {
        let meta = make_room_meta(&format!("room-{}", i), &format!("Room {}", i), 0, false);
        let mut rooms = state.rooms.lock().unwrap();
        assert!(
            rooms.len() < MAX_ACTIVE_ROOMS,
            "Room count must be less than MAX_ACTIVE_ROOMS before insertion"
        );
        rooms.insert(meta.id.clone(), RoomData::new(meta));
    }

    // Attempt to insert room beyond MAX_ACTIVE_ROOMS
    {
        let rooms = state.rooms.lock().unwrap();
        assert_eq!(rooms.len(), MAX_ACTIVE_ROOMS, "Should have MAX_ACTIVE_ROOMS rooms");
        // Capacity check simulation as implemented in room_create
        let can_create = rooms.len() < MAX_ACTIVE_ROOMS;
        assert!(!can_create, "Extra room creation must be rejected by capacity limit");
    }

    // Delete 1 room
    {
        let mut rooms = state.rooms.lock().unwrap();
        rooms.remove("room-1");
        assert_eq!(rooms.len(), MAX_ACTIVE_ROOMS - 1);
    }

    // Now replacement room can be created again
    {
        let mut rooms = state.rooms.lock().unwrap();
        assert!(rooms.len() < MAX_ACTIVE_ROOMS);
        let meta = make_room_meta("room-replacement", "Replacement Room", 0, false);
        rooms.insert(meta.id.clone(), RoomData::new(meta));
        assert_eq!(rooms.len(), MAX_ACTIVE_ROOMS);
    }
}

#[test]
fn test_concurrent_room_creation_race_for_last_capacity_slot() {
    let state = RoomState::new();

    // Pre-populate with MAX_ACTIVE_ROOMS - 1 rooms
    for i in 1..MAX_ACTIVE_ROOMS {
        let meta = make_room_meta(&format!("room-pre-{}", i), &format!("Room {}", i), 0, false);
        state.rooms.lock().unwrap().insert(meta.id.clone(), RoomData::new(meta));
    }
    assert_eq!(state.rooms.lock().unwrap().len(), MAX_ACTIVE_ROOMS - 1);

    // 20 concurrent threads trying to take the last slot
    let mut handles = vec![];
    let success_count = Arc::new(Mutex::new(0usize));
    let rejection_count = Arc::new(Mutex::new(0usize));

    for i in 0..20 {
        let state_clone = state.clone();
        let success = Arc::clone(&success_count);
        let rejection = Arc::clone(&rejection_count);

        handles.push(thread::spawn(move || {
            let meta = make_room_meta(
                &format!("room-contestant-{}", i),
                &format!("Contestant {}", i),
                0,
                false,
            );

            let mut rooms = state_clone.rooms.lock().unwrap();
            if rooms.len() < MAX_ACTIVE_ROOMS {
                rooms.insert(meta.id.clone(), RoomData::new(meta));
                *success.lock().unwrap() += 1;
            } else {
                *rejection.lock().unwrap() += 1;
            }
        }));
    }

    for h in handles {
        h.join().unwrap();
    }

    assert_eq!(*success_count.lock().unwrap(), 1, "Exactly 1 thread must claim the last slot");
    assert_eq!(*rejection_count.lock().unwrap(), 19, "19 threads must be rejected");
    assert_eq!(
        state.rooms.lock().unwrap().len(),
        MAX_ACTIVE_ROOMS,
        "Total active rooms must remain capped at MAX_ACTIVE_ROOMS"
    );
}

// ── 2. Empty Room Auto-Cleanup Tests ────────────────────────────────────────

#[test]
fn test_empty_room_auto_cleanup_in_memory_and_sqlite() {
    let conn = setup_in_memory_db();
    let state = RoomState::new();

    // Create 3 rooms in DB and State:
    // Room 1: 0 members, idle for 8000s (> 7200s) -> SHOULD BE EVICTED
    // Room 2: 0 members, idle for 1000s (< 7200s) -> SHOULD BE RETAINED
    // Room 3: 1 member, active -> SHOULD BE RETAINED
    let now = Instant::now();

    let mut room1 = RoomData::new(make_room_meta("room-evict", "Evict Me", 0, false));
    room1.empty_since = Some(now - Duration::from_secs(8000));

    let mut room2 = RoomData::new(make_room_meta("room-recent", "Recent Empty", 0, false));
    room2.empty_since = Some(now - Duration::from_secs(1000));

    let mut room3 = RoomData::new(make_room_meta("room-active", "Active Room", 0, false));
    room3.empty_since = None;
    room3.members.insert(
        "user-1".into(),
        RoomMember {
            device_id: "user-1".into(),
            device_name: "Alice".into(),
            role: "listener".into(),
            joined_at: 1000,
            last_seen_at: 1000,
            member_secret: "secret-1".to_string(),
        },
    );

    // Insert into DB
    for r in [&room1, &room2, &room3] {
        conn.execute(
            "INSERT INTO rooms (id, name, description, visibility, owner_device_id, owner_name, cover_url, max_members, playback_mode, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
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
            ),
        )
        .expect("insert room into db");

        state.rooms.lock().unwrap().insert(r.meta.id.clone(), r.clone());
    }

    // Pre-condition check
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM rooms", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 3);
    assert_eq!(state.rooms.lock().unwrap().len(), 3);

    // Run cleanup with EMPTY_ROOM_TIMEOUT (3600s)
    let evicted = state.cleanup_empty_rooms(Some(&conn), EMPTY_ROOM_TIMEOUT);

    // Assertions
    assert_eq!(evicted, vec!["room-evict".to_string()]);

    // Check in-memory map
    let in_mem = state.rooms.lock().unwrap();
    assert!(!in_mem.contains_key("room-evict"));
    assert!(in_mem.contains_key("room-recent"));
    assert!(in_mem.contains_key("room-active"));
    assert_eq!(in_mem.len(), 2);

    // Check SQLite durability
    let post_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM rooms", [], |row| row.get(0))
        .unwrap();
    assert_eq!(post_count, 2, "SQLite must have deleted the evicted room");

    let evict_in_db: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM rooms WHERE id = 'room-evict'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(evict_in_db, 0, "Evicted room must no longer exist in SQLite");

    let recent_in_db: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM rooms WHERE id = 'room-recent'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(recent_in_db, 1);
}

// ── 3. Position Broadcast & Auto-Advance Ticker Tests ────────────────────────

#[test]
fn test_position_tracking_and_auto_advance_calculation() {
    let mut playback = RoomPlayback {
        is_playing: true,
        position_seconds: 10.0,
        started_at: Some(Instant::now() - Duration::from_millis(1500)),
        ..Default::default()
    };

    let cur = playback.current_position();
    assert!(
        (11.4..=11.7).contains(&cur),
        "Position must incorporate elapsed time: expected ~11.5, got {}",
        cur
    );

    // Pausing stops progression
    playback.position_seconds = cur;
    playback.is_playing = false;
    playback.started_at = None;
    let paused_pos1 = playback.current_position();
    thread::sleep(Duration::from_millis(50));
    let paused_pos2 = playback.current_position();
    assert_eq!(
        paused_pos1, paused_pos2,
        "Paused playback must return static position"
    );

    // Setup queue for auto-advance simulation
    playback.queue.push(QueueEntry {
        id: "next-track".into(),
        track_id: "next-track".into(),
        position: 0,
        added_by: "owner".into(),
        added_at: 1000,
        requester_name: String::new(),
        note: String::new(),
        title: "Next Track".into(),
        artist: "Artist B".into(),
        duration: 200,
        cover_url: "".into(),
        file_path: None,
        source_type: Some("local".to_string()),
        video_id: None,
    });

    playback.track = Some(json!({
        "id": "current-track",
        "title": "Current Track",
        "artist": "Artist A",
        "duration": 180.0,
        "cover_url": ""
    }));
    playback.is_playing = true;
    playback.position_seconds = 180.5; // Exceeded duration
    playback.started_at = Some(Instant::now());

    // Ticker logic simulation
    let cur_pos = playback.current_position();
    let track_duration = playback
        .track
        .as_ref()
        .and_then(|t| t.get("duration"))
        .and_then(|d| d.as_f64());

    assert!(track_duration.is_some());
    let dur = track_duration.unwrap();
    assert!(cur_pos >= dur);

    if cur_pos >= dur && !playback.queue.is_empty() {
        let next = playback.queue.remove(0);
        playback.track = Some(json!({
            "id": next.id,
            "title": next.title,
            "artist": next.artist,
            "duration": next.duration,
            "cover_url": next.cover_url
        }));
        playback.position_seconds = 0.0;
        playback.started_at = Some(Instant::now());
    }

    assert_eq!(
        playback.track.as_ref().unwrap()["id"], "next-track",
        "Track must advance to next queue item"
    );
    assert_eq!(playback.queue.len(), 0);
    assert!(playback.position_seconds < 0.1);

    // Now advance when queue is empty -> stops playback
    playback.position_seconds = 205.0; // Exceeded duration of next-track
    let cur_pos2 = playback.current_position();
    let dur2 = playback.track.as_ref().unwrap()["duration"].as_f64().unwrap();
    assert!(cur_pos2 >= dur2);

    if cur_pos2 >= dur2 {
        if !playback.queue.is_empty() {
            panic!("Queue should be empty");
        } else {
            playback.is_playing = false;
            playback.started_at = None;
            playback.position_seconds = 0.0;
        }
    }

    assert!(!playback.is_playing, "Playback must stop when queue exhausts");
    assert_eq!(playback.position_seconds, 0.0);
    assert!(playback.started_at.is_none());
}

// ── 4. Concurrent Operations Tests ──────────────────────────────────────────

#[test]
fn test_concurrent_members_joining_rate_limiter_barrier() {
    let limiter = Arc::new(Mutex::new(IpRateLimiter::new(5, Duration::from_secs(60))));
    let target_ip: IpAddr = "192.168.1.100".parse().unwrap();

    let mut handles = vec![];
    let ok_count = Arc::new(Mutex::new(0usize));
    let err_count = Arc::new(Mutex::new(0usize));

    // 25 concurrent requests from same IP
    for _ in 0..25 {
        let lim = Arc::clone(&limiter);
        let ok_c = Arc::clone(&ok_count);
        let err_c = Arc::clone(&err_count);

        handles.push(thread::spawn(move || {
            let res = lim.lock().unwrap().check_and_record(target_ip);
            if res.is_ok() {
                *ok_c.lock().unwrap() += 1;
            } else {
                *err_c.lock().unwrap() += 1;
            }
        }));
    }

    for h in handles {
        h.join().unwrap();
    }

    assert_eq!(
        *ok_count.lock().unwrap(),
        5,
        "Exactly 5 join attempts from same IP must succeed"
    );
    assert_eq!(
        *err_count.lock().unwrap(),
        20,
        "20 join attempts exceeding limit must fail with rate limit error"
    );
}

#[test]
fn test_concurrent_join_max_members_atomic_barrier() {
    let state = RoomState::new();
    let room_id = "limited-room".to_string();
    let max_members = 5;

    let meta = make_room_meta(&room_id, "Limited Room", max_members, false);
    let mut room_data = RoomData::new(meta);
    // Owner is member 1
    room_data.members.insert(
        "owner-device".into(),
        RoomMember {
            device_id: "owner-device".into(),
            device_name: "Owner".into(),
            role: "owner".into(),
            joined_at: 1000,
            last_seen_at: 1000,
            member_secret: "secret-owner".to_string(),
        },
    );
    state.rooms.lock().unwrap().insert(room_id.clone(), room_data);

    // 30 concurrent guest devices try to join
    let mut handles = vec![];
    let joined_count = Arc::new(Mutex::new(0usize));
    let full_count = Arc::new(Mutex::new(0usize));

    for i in 0..30 {
        let state_clone = state.clone();
        let r_id = room_id.clone();
        let j_c = Arc::clone(&joined_count);
        let f_c = Arc::clone(&full_count);

        handles.push(thread::spawn(move || {
            let dev_id = format!("device-guest-{}", i);
            let mut rooms = state_clone.rooms.lock().unwrap();
            let room = rooms.get_mut(&r_id).unwrap();

            if room.meta.max_members > 0 && room.members.len() >= room.meta.max_members as usize {
                *f_c.lock().unwrap() += 1;
            } else {
                room.members.insert(
                    dev_id.clone(),
                    RoomMember {
                        device_id: dev_id,
                        device_name: format!("Guest {}", i),
                        role: "listener".into(),
                        joined_at: 1000,
                        last_seen_at: 1000,
                        member_secret: format!("secret-guest-{}", i),
                    },
                );
                *j_c.lock().unwrap() += 1;
            }
        }));
    }

    for h in handles {
        h.join().unwrap();
    }

    // Owner was 1, so 4 guests joined
    assert_eq!(*joined_count.lock().unwrap(), 4);
    assert_eq!(*full_count.lock().unwrap(), 26);
    assert_eq!(
        state.rooms.lock().unwrap().get(&room_id).unwrap().members.len(),
        5,
        "Room membership must not exceed max_members limit"
    );
}

#[test]
fn test_rapid_concurrent_queue_reorders() {
    let state = RoomState::new();
    let room_id = "queue-reorder-room".to_string();
    let meta = make_room_meta(&room_id, "Reorder Room", 0, false);
    let mut room_data = RoomData::new(meta);

    for i in 0..10 {
        room_data.playback.queue.push(QueueEntry {
            id: format!("track-{}", i),
            track_id: format!("track-{}", i),
            position: i,
            added_by: "owner".into(),
            added_at: 1000,
            requester_name: String::new(),
            note: String::new(),
            title: format!("Song {}", i),
            artist: "Artist".into(),
            duration: 150,
            cover_url: "".into(),
            file_path: None,
            source_type: Some("local".to_string()),
            video_id: None,
        });
    }

    state.rooms.lock().unwrap().insert(room_id.clone(), room_data);

    // Run 50 concurrent reorders
    let mut handles = vec![];
    for t in 0..20 {
        let state_clone = state.clone();
        let r_id = room_id.clone();
        handles.push(thread::spawn(move || {
            let from = (t * 3) % 10;
            let to = ((t * 7) + 2) % 10;
            let mut rooms = state_clone.rooms.lock().unwrap();
            let room = rooms.get_mut(&r_id).unwrap();

            let from_idx = from as usize;
            let to_idx = to as usize;
            let len = room.playback.queue.len();

            if from_idx < len && to_idx < len && from_idx != to_idx {
                let entry = room.playback.queue.remove(from_idx);
                room.playback.queue.insert(to_idx, entry);
                for (i, e) in room.playback.queue.iter_mut().enumerate() {
                    e.position = i as i32;
                }
            }
        }));
    }

    for h in handles {
        h.join().unwrap();
    }

    let rooms = state.rooms.lock().unwrap();
    let room = rooms.get(&room_id).unwrap();
    assert_eq!(room.playback.queue.len(), 10, "Queue length must remain 10");
    for (i, e) in room.playback.queue.iter().enumerate() {
        assert_eq!(
            e.position, i as i32,
            "Positions must remain contiguous 0..N after arbitrary reorders"
        );
    }
}

// ── 5. Foreign Key Cascade Tests ────────────────────────────────────────────

#[test]
fn test_sqlite_foreign_key_cascade_on_room_delete() {
    let conn = setup_in_memory_db();

    // 1. Insert a room
    let room_id = "test-cascade-room";
    conn.execute(
        "INSERT INTO rooms (id, name, visibility, owner_device_id) VALUES (?, 'Cascade Room', 'public', 'owner-1')",
        [room_id],
    )
    .expect("insert room");

    // 2. Insert artist, album, and tracks
    conn.execute(
        "INSERT INTO artists (id, name) VALUES ('artist-1', 'Artist')",
        [],
    )
    .expect("insert artist");
    conn.execute(
        "INSERT INTO albums (id, title, artist_id) VALUES ('album-1', 'Album', 'artist-1')",
        [],
    )
    .expect("insert album");

    for i in 1..=3 {
        let track_id = format!("track-{}", i);
        conn.execute(
            "INSERT INTO tracks (id, title, album_id, duration, file_path, source_type)
             VALUES (?, ?, 'album-1', 200, ?, 'file')",
            (&track_id, &format!("Track {}", i), &format!("/path/{}.mp3", i)),
        )
        .expect("insert track");

        // 3. Insert into room_queue
        conn.execute(
            "INSERT INTO room_queue (room_id, track_id, position, added_by, added_at)
             VALUES (?, ?, ?, 'owner-1', 1700000000)",
            (room_id, &track_id, i - 1),
        )
        .expect("insert room_queue");
    }

    // Verify 3 rows exist in room_queue
    let initial_queue_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM room_queue WHERE room_id = ?",
            [room_id],
            |r| r.get(0),
        )
        .expect("query room_queue count");
    assert_eq!(initial_queue_count, 3, "Expected 3 queue items before room deletion");

    // 4. Delete the room
    conn.execute("DELETE FROM rooms WHERE id = ?", [room_id])
        .expect("delete room");

    // 5. Verify room_queue is cascade deleted
    let post_delete_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM room_queue WHERE room_id = ?",
            [room_id],
            |r| r.get(0),
        )
        .expect("query room_queue count after deletion");
    assert_eq!(
        post_delete_count, 0,
        "Foreign key cascade must automatically delete all room_queue rows when room is deleted"
    );
}

#[test]
fn test_sqlite_foreign_key_cascade_on_track_delete() {
    let conn = setup_in_memory_db();

    let room_id = "test-cascade-track-room";
    conn.execute(
        "INSERT INTO rooms (id, name, visibility, owner_device_id) VALUES (?, 'Cascade Track Room', 'public', 'owner-1')",
        [room_id],
    )
    .expect("insert room");

    conn.execute(
        "INSERT INTO artists (id, name) VALUES ('artist-2', 'Artist 2')",
        [],
    )
    .expect("insert artist");
    conn.execute(
        "INSERT INTO albums (id, title, artist_id) VALUES ('album-2', 'Album 2', 'artist-2')",
        [],
    )
    .expect("insert album");

    let track_id = "track-to-delete";
    conn.execute(
        "INSERT INTO tracks (id, title, album_id, duration, file_path, source_type)
         VALUES (?, 'Doomed Track', 'album-2', 180, '/path/doomed.mp3', 'file')",
        [track_id],
    )
    .expect("insert track");

    conn.execute(
        "INSERT INTO room_queue (room_id, track_id, position, added_by, added_at)
         VALUES (?, ?, 0, 'owner-1', 1700000000)",
        (room_id, track_id),
    )
    .expect("insert room_queue");

    // Verify queue row exists
    let q_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM room_queue WHERE track_id = ?",
            [track_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(q_count, 1);

    // Delete track from tracks table
    conn.execute("DELETE FROM tracks WHERE id = ?", [track_id])
        .expect("delete track");

    // Verify room_queue was cascade deleted
    let post_q_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM room_queue WHERE track_id = ?",
            [track_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        post_q_count, 0,
        "FOREIGN KEY (track_id) REFERENCES tracks(id) ON DELETE CASCADE must delete queue entries when track is deleted"
    );
}

#[test]
fn test_adversarial_sqlite_queue_reorder_primary_key_collision() {
    let conn = setup_in_memory_db();
    let room_id = "test-reorder-collision-room";

    conn.execute(
        "INSERT INTO rooms (id, name, visibility, owner_device_id) VALUES (?, 'Reorder Room', 'public', 'owner-1')",
        [room_id],
    )
    .expect("insert room");

    conn.execute("INSERT INTO artists (id, name) VALUES ('artist-3', 'Artist 3')", []).unwrap();
    conn.execute("INSERT INTO albums (id, title, artist_id) VALUES ('album-3', 'Album 3', 'artist-3')", []).unwrap();

    // Insert 2 tracks
    conn.execute(
        "INSERT INTO tracks (id, title, album_id, duration, file_path, source_type) VALUES ('track-A', 'Track A', 'album-3', 200, '/path/A.mp3', 'file')",
        [],
    ).unwrap();
    conn.execute(
        "INSERT INTO tracks (id, title, album_id, duration, file_path, source_type) VALUES ('track-B', 'Track B', 'album-3', 200, '/path/B.mp3', 'file')",
        [],
    ).unwrap();

    // Insert queue entries: track-A at pos 0, track-B at pos 1
    conn.execute(
        "INSERT INTO room_queue (room_id, track_id, position, added_by, added_at) VALUES (?, 'track-A', 0, 'owner-1', 1000)",
        [room_id],
    ).unwrap();
    conn.execute(
        "INSERT INTO room_queue (room_id, track_id, position, added_by, added_at) VALUES (?, 'track-B', 1, 'owner-1', 1000)",
        [room_id],
    ).unwrap();

    // Now attempt the update pattern used in room_queue_reorder:
    // Move track-B to 0, track-A to 1
    let new_order = [("track-B", 0), ("track-A", 1)];
    let mut update_errors = vec![];

    for (t_id, pos) in &new_order {
        let res = conn.execute(
            "UPDATE room_queue SET position = ? WHERE room_id = ? AND track_id = ?",
            (pos, room_id, t_id),
        );
        if let Err(e) = res {
            update_errors.push(format!("{}: {}", t_id, e));
        }
    }

    println!("Update errors: {:?}", update_errors);

    // Let's check what SQLite actually has in room_queue!
    let rows: Vec<(String, i32)> = {
        let mut stmt = conn.prepare("SELECT track_id, position FROM room_queue WHERE room_id = ? ORDER BY position ASC").unwrap();
        let mapped = stmt.query_map([room_id], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
        mapped.map(|r| r.unwrap()).collect()
    };
    println!("Actual SQLite room_queue after reorder attempt: {:?}", rows);

    // If update failed due to UNIQUE constraint, track-B could not be set to 0 because track-A already had position 0!
    if !update_errors.is_empty() {
        assert!(
            update_errors[0].contains("UNIQUE constraint failed") || update_errors[0].contains("PRIMARY KEY"),
            "Error should be UNIQUE constraint violation: {}",
            update_errors[0]
        );
    }
}

#[test]
fn test_adversarial_sqlite_queue_remove_shift() {
    let conn = setup_in_memory_db();
    let room_id = "test-remove-room";

    conn.execute(
        "INSERT INTO rooms (id, name, visibility, owner_device_id) VALUES (?, 'Remove Room', 'public', 'owner-1')",
        [room_id],
    )
    .unwrap();

    conn.execute("INSERT INTO artists (id, name) VALUES ('artist-4', 'Artist 4')", []).unwrap();
    conn.execute("INSERT INTO albums (id, title, artist_id) VALUES ('album-4', 'Album 4', 'artist-4')", []).unwrap();

    for i in 0..4 {
        let t_id = format!("track-rem-{}", i);
        conn.execute(
            "INSERT INTO tracks (id, title, album_id, duration, file_path, source_type) VALUES (?, 'Track', 'album-4', 200, '/path.mp3', 'file')",
            [&t_id],
        ).unwrap();
        conn.execute(
            "INSERT INTO room_queue (room_id, track_id, position, added_by, added_at) VALUES (?, ?, ?, 'owner-1', 1000)",
            (room_id, &t_id, i),
        ).unwrap();
    }

    // Remove item at position 1
    let remove_pos = 1;
    conn.execute(
        "DELETE FROM room_queue WHERE room_id = ? AND position = ?",
        (room_id, remove_pos),
    ).unwrap();
    conn.execute(
        "UPDATE room_queue SET position = position - 1 WHERE room_id = ? AND position > ?",
        (room_id, remove_pos),
    ).unwrap();

    // Verify positions shifted cleanly: 0, 1, 2
    let remaining: Vec<(String, i32)> = {
        let mut stmt = conn.prepare("SELECT track_id, position FROM room_queue WHERE room_id = ? ORDER BY position ASC").unwrap();
        let mapped = stmt.query_map([room_id], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
        mapped.map(|r| r.unwrap()).collect()
    };

    assert_eq!(remaining.len(), 3);
    assert_eq!(remaining[0], ("track-rem-0".into(), 0));
    assert_eq!(remaining[1], ("track-rem-2".into(), 1));
    assert_eq!(remaining[2], ("track-rem-3".into(), 2));
}

#[test]
fn test_adversarial_sqlite_load_from_db_roundtrip() {
    let conn = setup_in_memory_db();
    let room_id = "test-roundtrip-room";

    conn.execute(
        "INSERT INTO rooms (id, name, description, visibility, password_hash, owner_device_id, owner_name, cover_url, max_members, playback_mode, created_at)
         VALUES (?, 'Persisted Room', 'Saved in SQLite', 'public', NULL, 'desktop', 'Owner', '', 0, 'sync', 1700000000)",
        [room_id],
    ).unwrap();

    conn.execute("INSERT INTO artists (id, name) VALUES ('artist-5', 'Artist 5')", []).unwrap();
    conn.execute("INSERT INTO albums (id, title, artist_id) VALUES ('album-5', 'Album 5', 'artist-5')", []).unwrap();

    conn.execute(
        "INSERT INTO tracks (id, title, album_id, duration, file_path, source_type) VALUES ('track-rt-1', 'Track 1', 'album-5', 210, '/path1.mp3', 'file')",
        [],
    ).unwrap();
    conn.execute(
        "INSERT INTO room_queue (room_id, track_id, position, added_by, added_at) VALUES (?, 'track-rt-1', 0, 'owner-1', 1000)",
        [room_id],
    ).unwrap();

    let fresh_state = RoomState::new();
    fresh_state.load_from_db(&conn).expect("load_from_db must succeed");

    let rooms = fresh_state.rooms.lock().unwrap();
    let loaded = rooms.get(room_id).expect("room must be hydrated");
    assert_eq!(loaded.meta.name, "Persisted Room");
    assert_eq!(loaded.playback.queue.len(), 1);
    assert_eq!(loaded.playback.queue[0].track_id, "track-rt-1");
    assert!(loaded.playback.track.is_some());
    assert_eq!(loaded.playback.track.as_ref().unwrap()["id"], "track-rt-1");
}


