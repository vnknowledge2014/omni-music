//! Adversarial stress test harness for Milestone 2:
//! - Flaw #3: Duplicate track addition and undo reversibility
//! - Flaw #4: Exact position restoration and collision safety
//! - Flaw #6: Two-phase undo transaction commit and retryability

use app_lib::db::{
    add_track_to_playlist_checked, get_playlist_track_at_index, get_playlist_tracks,
    init_db, insert_playlist, insert_track, insert_track_into_playlist_at_position,
    mark_undo_entry_completed, peek_latest_undo_entry, pop_latest_undo_entry, push_undo_entry,
    remove_track_from_playlist, stable_id, Playlist, SourceType, Track,
};
use rusqlite::Connection;
use serde_json::json;

fn make_test_conn() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    init_db(&conn).unwrap();
    conn
}

fn create_track(conn: &Connection, seed: &str, title: &str) -> String {
    let tid = stable_id(seed);
    let track = Track {
        id: tid.clone(),
        title: title.to_string(),
        artist: "Test Artist".to_string(),
        album: "Test Album".to_string(),
        duration: 200,
        cover_url: String::new(),
        file_path: format!("/music/{}.mp3", seed),
        is_favorite: false,
        play_count: 0,
        genre: Some("Pop".to_string()),
        source_type: SourceType::File,
        video_id: None,
        year: None,
    };
    insert_track(conn, &track).unwrap();
    tid
}

fn create_playlist(conn: &Connection, id: &str, name: &str) {
    let pl = Playlist {
        id: id.to_string(),
        name: name.to_string(),
        description: None,
        cover_url: String::new(),
        created_at: 1000,
    };
    insert_playlist(conn, &pl).unwrap();
}

#[test]
fn test_adversarial_duplicate_track_undo_safety() {
    let conn = make_test_conn();
    let pl_id = "adv-pl-dup";
    create_playlist(&conn, pl_id, "Adversarial Duplicate Test");

    // Populate with 5 initial tracks: T1 to T5
    let mut initial_ids = Vec::new();
    for i in 1..=5 {
        let tid = create_track(&conn, &format!("seed-dup-{}", i), &format!("Song {}", i));
        let added = add_track_to_playlist_checked(&conn, pl_id, &tid).unwrap();
        assert!(added, "Initial track {} must be added", tid);
        initial_ids.push(tid);
    }

    let initial = get_playlist_tracks(&conn, pl_id).unwrap();
    assert_eq!(initial.len(), 5);

    // Scenario 1: Attempt to add ONLY duplicates [initial_ids[1], initial_ids[3]]
    let dup2 = add_track_to_playlist_checked(&conn, pl_id, &initial_ids[1]).unwrap();
    let dup4 = add_track_to_playlist_checked(&conn, pl_id, &initial_ids[3]).unwrap();
    assert!(!dup2, "Duplicate track 2 must return false");
    assert!(!dup4, "Duplicate track 4 must return false");

    // An undo payload with empty added_track_ids (since 0 were added)
    let added_ids: Vec<String> = vec![];
    for tid in &added_ids {
        conn.execute(
            "DELETE FROM playlist_tracks WHERE playlist_id = ?1 AND track_id = ?2",
            rusqlite::params![pl_id, tid],
        )
        .unwrap();
    }
    let after_dup_undo = get_playlist_tracks(&conn, pl_id).unwrap();
    assert_eq!(after_dup_undo.len(), 5, "No pre-existing tracks should be deleted on duplicate undo");

    // Scenario 2: Mixed batch addition: [initial_ids[0] (dup), t-6 (new), initial_ids[2] (dup), t-7 (new)]
    let tid6 = create_track(&conn, "seed-dup-6", "Song 6");
    let tid7 = create_track(&conn, "seed-dup-7", "Song 7");

    let mut newly_added = Vec::new();
    for tid in &[&initial_ids[0], &tid6, &initial_ids[2], &tid7] {
        let added = add_track_to_playlist_checked(&conn, pl_id, tid).unwrap();
        if added {
            newly_added.push(tid.to_string());
        }
    }
    assert_eq!(newly_added, vec![tid6.clone(), tid7.clone()]);

    let current = get_playlist_tracks(&conn, pl_id).unwrap();
    assert_eq!(current.len(), 7);
    assert_eq!(current[5].id, tid6);
    assert_eq!(current[6].id, tid7);

    // Execute undo for the mixed batch
    for tid in &newly_added {
        conn.execute(
            "DELETE FROM playlist_tracks WHERE playlist_id = ?1 AND track_id = ?2",
            rusqlite::params![pl_id, tid],
        )
        .unwrap();
    }

    let restored = get_playlist_tracks(&conn, pl_id).unwrap();
    assert_eq!(restored.len(), 5, "Only newly added tracks must be removed by undo");
    for i in 0..5 {
        assert_eq!(restored[i].id, initial_ids[i], "Track at index {} must remain untouched", i);
    }
}

#[test]
fn test_adversarial_position_restoration_permutations() {
    let conn = make_test_conn();
    let pl_id = "adv-pl-pos";
    create_playlist(&conn, pl_id, "Adversarial Position Test");

    // 6 tracks: A, B, C, D, E, F
    let letters = ["A", "B", "C", "D", "E", "F"];
    let mut track_ids = Vec::new();
    for l in &letters {
        let tid = create_track(&conn, &format!("seed-pos-{}", l), &format!("Song {}", l));
        add_track_to_playlist_checked(&conn, pl_id, &tid).unwrap();
        track_ids.push(tid);
    }

    // Step 1: Remove track at index 0 ('A', position 1)
    let (tr_a, pos_a) = get_playlist_track_at_index(&conn, pl_id, 0).unwrap().unwrap();
    assert_eq!(tr_a.id, track_ids[0]);
    assert_eq!(pos_a, 1);
    remove_track_from_playlist(&conn, pl_id, 0).unwrap();

    let cur1 = get_playlist_tracks(&conn, pl_id).unwrap();
    assert_eq!(cur1.len(), 5);
    assert_eq!(cur1[0].id, track_ids[1]);

    // Step 2: Remove track at intermediate index 2 ('D', position 4)
    let (tr_d, pos_d) = get_playlist_track_at_index(&conn, pl_id, 2).unwrap().unwrap();
    assert_eq!(tr_d.id, track_ids[3]);
    assert_eq!(pos_d, 4);
    remove_track_from_playlist(&conn, pl_id, 2).unwrap();

    let cur2 = get_playlist_tracks(&conn, pl_id).unwrap();
    assert_eq!(cur2.len(), 4);
    assert_eq!(cur2[0].id, track_ids[1]); // B
    assert_eq!(cur2[1].id, track_ids[2]); // C
    assert_eq!(cur2[2].id, track_ids[4]); // E
    assert_eq!(cur2[3].id, track_ids[5]); // F

    // Step 3: Concurrently append a new track 'G' to the end
    let tid_g = create_track(&conn, "seed-pos-G", "Song G");
    add_track_to_playlist_checked(&conn, pl_id, &tid_g).unwrap();

    let cur3 = get_playlist_tracks(&conn, pl_id).unwrap();
    assert_eq!(cur3.len(), 5);
    assert_eq!(cur3[4].id, tid_g);

    // Step 4: Undo removal of 'D' (restore to target_position = pos_d = 4)
    insert_track_into_playlist_at_position(&conn, pl_id, &tr_d.id, pos_d).unwrap();

    let cur4 = get_playlist_tracks(&conn, pl_id).unwrap();
    assert_eq!(cur4.len(), 6);
    // Expected order: B, C, D, E, F, G
    let ids4: Vec<String> = cur4.iter().map(|t| t.id.clone()).collect();
    assert_eq!(
        ids4,
        vec![
            track_ids[1].clone(),
            track_ids[2].clone(),
            track_ids[3].clone(),
            track_ids[4].clone(),
            track_ids[5].clone(),
            tid_g.clone(),
        ]
    );

    // Step 5: Undo removal of 'A' (restore to target_position = pos_a = 1)
    insert_track_into_playlist_at_position(&conn, pl_id, &tr_a.id, pos_a).unwrap();

    let cur5 = get_playlist_tracks(&conn, pl_id).unwrap();
    assert_eq!(cur5.len(), 7);
    // Expected order: A, B, C, D, E, F, G
    let ids5: Vec<String> = cur5.iter().map(|t| t.id.clone()).collect();
    assert_eq!(
        ids5,
        vec![
            track_ids[0].clone(),
            track_ids[1].clone(),
            track_ids[2].clone(),
            track_ids[3].clone(),
            track_ids[4].clone(),
            track_ids[5].clone(),
            tid_g.clone(),
        ]
    );

    // Step 6: Adversarial re-insertion test:
    // If 'C' already exists in the playlist, calling insert_track_into_playlist_at_position
    // for 'C' at position 3 must remove the existing occurrence and place it at pos 3 without UNIQUE error.
    insert_track_into_playlist_at_position(&conn, pl_id, &track_ids[2], 3).unwrap();
    let cur6 = get_playlist_tracks(&conn, pl_id).unwrap();
    let c_count = cur6.iter().filter(|t| t.id == track_ids[2]).count();
    assert_eq!(c_count, 1, "Track C must appear exactly once without collision");
}

#[test]
fn test_adversarial_hundred_track_stress_and_no_unique_collisions() {
    let conn = make_test_conn();
    let pl_id = "adv-pl-100";
    create_playlist(&conn, pl_id, "100 Track Stress Test");

    // Insert 100 tracks
    for i in 1..=100 {
        let tid = create_track(&conn, &format!("seed-100-{:03}", i), &format!("Title {:03}", i));
        add_track_to_playlist_checked(&conn, pl_id, &tid).unwrap();
    }

    let initial = get_playlist_tracks(&conn, pl_id).unwrap();
    assert_eq!(initial.len(), 100);

    // Remove 20 tracks from various positions (remove index 5 repeatedly)
    let mut removed_records = Vec::new();
    for _ in 0..20 {
        let (tr, pos) = get_playlist_track_at_index(&conn, pl_id, 5).unwrap().unwrap();
        remove_track_from_playlist(&conn, pl_id, 5).unwrap();
        removed_records.push((tr.id, pos));
    }

    let remaining = get_playlist_tracks(&conn, pl_id).unwrap();
    assert_eq!(remaining.len(), 80);

    // Restore all 20 tracks in reverse removal order
    for (tid, orig_pos) in removed_records.into_iter().rev() {
        insert_track_into_playlist_at_position(&conn, pl_id, &tid, orig_pos).unwrap();
    }

    let restored = get_playlist_tracks(&conn, pl_id).unwrap();
    assert_eq!(restored.len(), 100, "All 100 tracks must be restored without any unique constraint error");

    // Verify all positions in DB are unique and ordered
    let mut stmt = conn
        .prepare("SELECT position FROM playlist_tracks WHERE playlist_id = ?1 ORDER BY position")
        .unwrap();
    let positions: Vec<u32> = stmt
        .query_map([pl_id], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();

    assert_eq!(positions.len(), 100);
    for window in positions.windows(2) {
        assert!(
            window[0] < window[1],
            "Positions must be strictly increasing: {} vs {}",
            window[0],
            window[1]
        );
    }
}

#[test]
fn test_adversarial_two_phase_undo_retryability() {
    let conn = make_test_conn();

    // Push 3 entries:
    // Entry 1 (oldest): action "op1"
    let id1 = push_undo_entry(&conn, "sess1", "op1", "Operation 1", &json!({"k": 1}).to_string()).unwrap();
    // Entry 2 (middle): action "op2_fails"
    let id2 = push_undo_entry(&conn, "sess1", "op2_fails", "Operation 2 (Will Fail)", &json!({"k": 2}).to_string()).unwrap();
    // Entry 3 (latest): action "op3"
    let id3 = push_undo_entry(&conn, "sess1", "op3", "Operation 3", &json!({"k": 3}).to_string()).unwrap();

    // Phase 1 for Entry 3: peek
    let peek3 = peek_latest_undo_entry(&conn).unwrap().expect("peek3");
    assert_eq!(peek3.id, id3);
    assert!(!peek3.undone);

    // Simulate success of Entry 3 inverse action:
    mark_undo_entry_completed(&conn, id3).unwrap();

    // Verify Entry 3 is marked undone = 1
    let peek2 = peek_latest_undo_entry(&conn).unwrap().expect("peek2");
    assert_eq!(peek2.id, id2);
    assert!(!peek2.undone);

    // Phase 1 for Entry 2: peek
    // Simulate FAILURE of Entry 2 inverse action:
    // Notice: we do NOT call mark_undo_entry_completed(&conn, id2)
    // Now peek again: MUST STILL return Entry 2!
    let peek2_again = peek_latest_undo_entry(&conn).unwrap().expect("peek2 again");
    assert_eq!(peek2_again.id, id2, "Failed undo entry must remain at top of undo stack");
    assert!(!peek2_again.undone, "Failed undo entry must retain undone = 0");

    // Entry 1 must NOT be exposed while Entry 2 has not succeeded
    assert_ne!(peek2_again.id, id1);

    // Simulate RETRY after remediation:
    // Now Entry 2 inverse succeeds!
    mark_undo_entry_completed(&conn, id2).unwrap();

    // Now peek should finally expose Entry 1
    let peek1 = peek_latest_undo_entry(&conn).unwrap().expect("peek1");
    assert_eq!(peek1.id, id1);
    assert!(!peek1.undone);

    // Complete Entry 1 using pop_latest_undo_entry wrapper
    let popped1 = pop_latest_undo_entry(&conn).unwrap().expect("popped1");
    assert_eq!(popped1.id, id1);

    // Now undo stack is empty
    let empty_peek = peek_latest_undo_entry(&conn).unwrap();
    assert!(empty_peek.is_none(), "Undo stack must be empty when all entries completed");
}
