//! Adversarial stress test harness for Milestone 2:
//! Optimistic Concurrency Control (OCC) Memory Consolidation and Dream lock release.
//!
//! Evaluates:
//! 1. Concurrent deletion of candidate memories while consolidation computes
//! 2. Concurrent modification of candidate memories
//! 3. Concurrent clearing of all memories (zero ghost resurrection)
//! 4. Concurrent insertion of non-candidate memories (preserved on commit)
//! 5. Fail-closed behavior on empty or whitespace summary payloads
//! 6. Multi-threaded race condition stress harness with WAL-mode SQLite
//! 7. FTS5 full-text search index synchronization and consistency

use app_lib::db::{
    add_agent_memory, clear_agent_memories, delete_agent_memory, get_all_agent_memories,
    get_consolidatable_memory, init_db, replace_consolidated_memory_optimistic,
    search_agent_memory,
};
use rusqlite::{params, Connection};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

fn make_test_conn() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    init_db(&conn).unwrap();
    conn
}

#[test]
fn test_occ_memory_concurrent_delete_aborts_and_preserves_remaining() {
    let conn = make_test_conn();
    for i in 1..=10 {
        add_agent_memory(&conn, "fact", &format!("Fact number {}", i)).unwrap();
    }

    let candidates = get_consolidatable_memory(&conn).unwrap();
    assert_eq!(candidates.len(), 10);

    // Adversarially delete candidate #3 and candidate #7
    delete_agent_memory(&conn, &candidates[2].0).unwrap();
    delete_agent_memory(&conn, &candidates[6].0).unwrap();

    // Attempt optimistic replace with stale candidate set
    let res = replace_consolidated_memory_optimistic(
        &conn,
        &candidates,
        "Consolidated core facts from 10 facts",
    )
    .unwrap();

    assert!(!res, "OCC transaction must abort when candidates were deleted concurrently");

    // Verify all remaining 8 memories are intact
    let remaining = get_consolidatable_memory(&conn).unwrap();
    assert_eq!(remaining.len(), 8);

    // Verify aborted summary was NOT inserted
    let search = search_agent_memory(&conn, "Consolidated", 5).unwrap();
    assert!(search.is_empty(), "aborted consolidation must never insert summary");

    // Verify FTS5 integrity
    let fts_fact1 = search_agent_memory(&conn, "Fact", 20).unwrap();
    assert_eq!(fts_fact1.len(), 8);

    let integrity: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
}

#[test]
fn test_occ_memory_concurrent_clear_prevents_resurrection() {
    let conn = make_test_conn();
    for i in 1..=6 {
        add_agent_memory(&conn, "fact", &format!("Pre-existing memory {}", i)).unwrap();
    }

    let candidates = get_consolidatable_memory(&conn).unwrap();
    assert_eq!(candidates.len(), 6);

    // User clears all memories while LLM consolidation is computing
    clear_agent_memories(&conn).unwrap();

    let res = replace_consolidated_memory_optimistic(
        &conn,
        &candidates,
        "Resurrected phantom summary",
    )
    .unwrap();

    assert!(!res, "OCC transaction must abort cleanly after clear_agent_memories");

    // Database must remain completely empty (zero ghost memories)
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM agent_memory", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0, "no ghost memories resurrected in agent_memory");

    let fts_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM agent_memory_fts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(fts_count, 0, "no orphan records left in agent_memory_fts");
}

#[test]
fn test_occ_memory_concurrent_content_modification_aborts_and_preserves_update() {
    let conn = make_test_conn();
    for i in 1..=6 {
        add_agent_memory(&conn, "fact", &format!("Initial fact {}", i)).unwrap();
    }

    let candidates = get_consolidatable_memory(&conn).unwrap();
    assert_eq!(candidates.len(), 6);

    // User updates candidate #0 with new critical user preference
    conn.execute(
        "UPDATE agent_memory SET content = 'User specifically requested only FLAC audio' WHERE id = ?1",
        params![&candidates[0].0],
    )
    .unwrap();

    let res = replace_consolidated_memory_optimistic(
        &conn,
        &candidates,
        "Consolidated facts that would overwrite FLAC preference",
    )
    .unwrap();

    assert!(!res, "OCC must abort when content was modified concurrently");

    // The user's updated content must NOT be overwritten or reverted
    let all_memories = get_all_agent_memories(&conn).unwrap();
    assert_eq!(all_memories.len(), 6);
    let updated = all_memories.iter().find(|m| m.id == candidates[0].0).unwrap();
    assert_eq!(updated.content, "User specifically requested only FLAC audio");

    let search_flac = search_agent_memory(&conn, "FLAC", 5).unwrap();
    assert_eq!(search_flac.len(), 1);
    assert_eq!(search_flac[0], "User specifically requested only FLAC audio");

    let search_summary = search_agent_memory(&conn, "Consolidated", 5).unwrap();
    assert!(search_summary.is_empty(), "aborted summary must not exist");
}

#[test]
fn test_occ_memory_concurrent_insert_is_preserved_on_success() {
    let conn = make_test_conn();
    for i in 1..=6 {
        add_agent_memory(&conn, "fact", &format!("Base memory {}", i)).unwrap();
    }

    let candidates = get_consolidatable_memory(&conn).unwrap();
    assert_eq!(candidates.len(), 6);

    // During LLM processing, an unrelated new memory arrives
    add_agent_memory(&conn, "preference", "Brand new user preference added concurrently").unwrap();

    let res = replace_consolidated_memory_optimistic(
        &conn,
        &candidates,
        "Consolidated summary of base memories 1-6",
    )
    .unwrap();

    assert!(res, "OCC should succeed if all candidate memories are intact");

    // Candidates 1..6 deleted, summary inserted, and brand new memory preserved!
    let all_memories = get_all_agent_memories(&conn).unwrap();
    assert_eq!(all_memories.len(), 2, "must contain exactly 1 summary + 1 concurrent new memory");

    let types: Vec<&str> = all_memories.iter().map(|m| m.r#type.as_str()).collect();
    assert!(types.contains(&"summary"));
    assert!(types.contains(&"preference"));

    let new_pref = all_memories.iter().find(|m| m.r#type == "preference").unwrap();
    assert_eq!(new_pref.content, "Brand new user preference added concurrently");
}

#[test]
fn test_occ_memory_edge_cases_and_payload_validation() {
    let conn = make_test_conn();
    for i in 1..=6 {
        add_agent_memory(&conn, "fact", &format!("Fact item {}", i)).unwrap();
    }
    let candidates = get_consolidatable_memory(&conn).unwrap();

    // 1. Empty candidates slice
    let res = replace_consolidated_memory_optimistic(&conn, &[], "Consolidated summary").unwrap();
    assert!(!res, "empty candidates must return Ok(false)");

    // 2. Empty string content
    let res = replace_consolidated_memory_optimistic(&conn, &candidates, "").unwrap();
    assert!(!res, "empty summary must return Ok(false)");

    // 3. Whitespace only content
    let res = replace_consolidated_memory_optimistic(&conn, &candidates, "   \n\t  \r\n  ").unwrap();
    assert!(!res, "whitespace summary must return Ok(false)");

    // 4. Phantom candidate ID that never existed
    let mut fake_candidates = candidates.clone();
    fake_candidates.push(("non-existent-uuid-12345".to_string(), "ghost content".to_string()));
    let res = replace_consolidated_memory_optimistic(&conn, &fake_candidates, "Valid summary").unwrap();
    assert!(!res, "non-existent candidate ID must abort transaction");

    // 5. Minor content mismatch (trailing space)
    let mut modified_candidates = candidates.clone();
    modified_candidates[0].1 = format!("{} ", modified_candidates[0].1);
    let res = replace_consolidated_memory_optimistic(&conn, &modified_candidates, "Valid summary").unwrap();
    assert!(!res, "content mismatch (trailing space) must abort transaction");

    // Verify all original 6 memories are completely preserved
    let after = get_consolidatable_memory(&conn).unwrap();
    assert_eq!(after.len(), 6, "all 6 memories must remain untouched");
}

#[test]
fn test_occ_memory_multi_threaded_stress_harness() {
    let temp_dir = tempfile::tempdir().unwrap();
    let db_path = temp_dir.path().join("stress_occ.db");

    // Initialize DB with WAL mode
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA busy_timeout = 5000;
             PRAGMA synchronous = NORMAL;",
        )
        .unwrap();
        init_db(&conn).unwrap();
    }

    let shared_db = Arc::new(Mutex::new(Connection::open(&db_path).unwrap()));

    // Run 25 concurrent contention cycles
    for cycle in 0..25 {
        // Setup 6 candidate facts
        {
            let conn = shared_db.lock().unwrap();
            clear_agent_memories(&conn).unwrap();
            for i in 1..=6 {
                add_agent_memory(&conn, "fact", &format!("Cycle {} Fact {}", cycle, i)).unwrap();
            }
        }

        let candidates = {
            let conn = shared_db.lock().unwrap();
            get_consolidatable_memory(&conn).unwrap()
        };
        assert_eq!(candidates.len(), 6);

        let shared_db_clone = Arc::clone(&shared_db);
        let candidates_clone = candidates.clone();
        let action = cycle % 4; // 0: delete, 1: modify, 2: clear, 3: concurrent add

        let handle = thread::spawn(move || {
            thread::sleep(Duration::from_millis(5));
            let conn = shared_db_clone.lock().unwrap();
            match action {
                0 => {
                    // Delete candidate 2
                    let _ = delete_agent_memory(&conn, &candidates_clone[2].0);
                }
                1 => {
                    // Modify candidate 0
                    let _ = conn.execute(
                        "UPDATE agent_memory SET content = 'interfering update' WHERE id = ?1",
                        params![&candidates_clone[0].0],
                    );
                }
                2 => {
                    // Clear all
                    let _ = clear_agent_memories(&conn);
                }
                3 => {
                    // Non-conflicting add
                    let _ = add_agent_memory(&conn, "preference", "Concurrent preference");
                }
                _ => {}
            }
        });

        // Simulating Dream LLM latency
        thread::sleep(Duration::from_millis(15));
        handle.join().unwrap();

        // Attempt optimistic consolidation
        let conn = shared_db.lock().unwrap();
        let res = replace_consolidated_memory_optimistic(
            &conn,
            &candidates,
            &format!("Summary for cycle {}", cycle),
        )
        .unwrap();

        match action {
            0..=2 => {
                assert!(
                    !res,
                    "cycle {}: OCC MUST abort on concurrent delete/modify/clear (action {})",
                    cycle, action
                );
            }
            3 => {
                assert!(
                    res,
                    "cycle {}: OCC MUST succeed when candidates were not modified (action 3)",
                    cycle
                );
            }
            _ => unreachable!(),
        }

        // Integrity check every cycle
        let integrity: String = conn
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .unwrap();
        assert_eq!(integrity, "ok", "cycle {}: DB integrity must remain ok", cycle);
    }
}
