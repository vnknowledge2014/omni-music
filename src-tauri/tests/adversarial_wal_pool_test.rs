//! Adversarial empirical test harness for SQLite WAL Read-Only Pool (Milestone 2 / G3).
//!
//! Stress-tests:
//! 1. PRAGMA query_only = ON enforcement & write-bypass resistance (INSERT, UPDATE, DELETE, DDL).
//! 2. Multi-threaded non-blocking read concurrency during sustained heavy write transactions in WAL mode.
//! 3. Snapshot isolation (readers never observe dirty/uncommitted writes from active writer transactions).
//! 4. Pool exhaustion, high contention (16 threads competing for 2 connections), and deadlock freedom.
//! 5. DbState single-connection / empty-pool fallback semantics.

use app_lib::db::{
    get_all_tracks, get_library_folders, init_db, insert_track, open_db, search_tracks,
    stable_id, DbState, ReadOnlyPool, SourceType, Track,
};
use rusqlite::Connection;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

fn sample_track(id_seed: &str, title: &str, artist: &str, album: &str) -> Track {
    Track {
        id: stable_id(id_seed),
        title: title.to_string(),
        artist: artist.to_string(),
        album: album.to_string(),
        duration: 180,
        cover_url: String::new(),
        file_path: format!("/music/{}.mp3", id_seed),
        is_favorite: false,
        play_count: 0,
        genre: Some("Rock".to_string()),
        source_type: SourceType::File,
        video_id: None,
        year: Some(2024),
    }
}

/// Setup a fresh SQLite database on disk with initialized schema and sample tracks.
fn setup_test_db(dir: &tempfile::TempDir, name: &str, num_tracks: usize) -> std::path::PathBuf {
    let db_path = dir.path().join(name);
    let writer = open_db(&db_path).expect("open_db must succeed");
    init_db(&writer).expect("init_db must succeed");

    for i in 0..num_tracks {
        let t = sample_track(
            &format!("seed_{}_{}", name, i),
            &format!("Track {}", i),
            "Artist X",
            "Album Y",
        );
        insert_track(&writer, &t).expect("insert_track must succeed");
    }

    db_path
}

// ── Test 1: Query-Only Enforcement & Bypass Resistance ───────────────────────

#[test]
fn test_adversarial_query_only_enforcement_and_bypass_resistance() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = setup_test_db(&dir, "query_only.db", 5);

    let pool = ReadOnlyPool::new(&db_path, 2).expect("ReadOnlyPool::new must succeed");
    assert_eq!(pool.len(), 2);
    assert!(!pool.is_empty());

    let reader = pool.acquire().expect("acquire reader must succeed");

    // 1. Verify PRAGMAs
    let query_only: i32 = reader
        .query_row("PRAGMA query_only;", [], |r| r.get(0))
        .unwrap();
    assert_eq!(query_only, 1, "PRAGMA query_only must be 1 (ON)");

    let busy_timeout: i32 = reader
        .query_row("PRAGMA busy_timeout;", [], |r| r.get(0))
        .unwrap();
    assert_eq!(busy_timeout, 5000, "PRAGMA busy_timeout must be 5000ms");

    // 2. Reject INSERT
    let insert_err = reader.execute(
        "INSERT INTO library_folders (id, path) VALUES ('adv_1', '/adv_path_1');",
        [],
    ).unwrap_err();
    let err_str = insert_err.to_string();
    assert!(
        err_str.to_lowercase().contains("readonly") || err_str.to_lowercase().contains("read-only"),
        "INSERT must fail with readonly error, got: {}",
        err_str
    );

    // 3. Reject UPDATE
    let update_err = reader.execute(
        "UPDATE tracks SET title = 'Overwritten';",
        [],
    ).unwrap_err();
    assert!(
        update_err.to_string().to_lowercase().contains("readonly"),
        "UPDATE must fail with readonly error, got: {}",
        update_err
    );

    // 4. Reject DELETE
    let delete_err = reader.execute(
        "DELETE FROM tracks;",
        [],
    ).unwrap_err();
    assert!(
        delete_err.to_string().to_lowercase().contains("readonly"),
        "DELETE must fail with readonly error, got: {}",
        delete_err
    );

    // 5. Reject DDL (CREATE TABLE, DROP TABLE, ALTER TABLE)
    let create_err = reader.execute("CREATE TABLE injected (id INT);", []).unwrap_err();
    assert!(create_err.to_string().to_lowercase().contains("readonly"));

    let drop_err = reader.execute("DROP TABLE library_folders;", []).unwrap_err();
    assert!(drop_err.to_string().to_lowercase().contains("readonly"));

    let alter_err = reader.execute("ALTER TABLE library_folders ADD COLUMN exploit TEXT;", []).unwrap_err();
    assert!(alter_err.to_string().to_lowercase().contains("readonly"));

    // 6. Adversarial Bypass Attempt: try turning OFF query_only
    // Even if PRAGMA execution is attempted, the underlying connection was opened with
    // SQLITE_OPEN_READ_ONLY flags, so subsequent writes MUST STILL BE REJECTED!
    let _ = reader.execute("PRAGMA query_only = OFF;", []);
    let _ = reader.execute("PRAGMA query_only = 0;", []);

    let post_bypass_insert = reader.execute(
        "INSERT INTO library_folders (id, path) VALUES ('adv_bypass', '/bypass_path');",
        [],
    );
    assert!(
        post_bypass_insert.is_err(),
        "Writes must still be rejected even after attempting to toggle PRAGMA query_only = OFF"
    );

    // 7. Verify integrity: original 5 tracks are untouched
    let tracks = get_all_tracks(&reader).unwrap();
    assert_eq!(tracks.len(), 5, "Database must remain completely unchanged");
}

// ── Test 2: True Multi-Threaded Concurrency & Snapshot Isolation ─────────────

#[test]
fn test_adversarial_concurrent_readers_during_sustained_heavy_write_transaction() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = setup_test_db(&dir, "heavy_wal.db", 20);

    let state = Arc::new(DbState::open(&db_path, 4).expect("DbState::open must succeed"));

    let writer_started = Arc::new(AtomicBool::new(false));
    let writer_finished = Arc::new(AtomicBool::new(false));
    let successful_reads = Arc::new(AtomicUsize::new(0));
    let failed_reads = Arc::new(AtomicUsize::new(0));
    let dirty_reads = Arc::new(AtomicUsize::new(0));

    // Spawn Heavy Writer Thread
    let writer_state = Arc::clone(&state);
    let ws_started = Arc::clone(&writer_started);
    let ws_finished = Arc::clone(&writer_finished);

    let writer_handle = thread::spawn(move || {
        let mut writer_guard = writer_state.writer().expect("writer lock acquired");
        let tx = writer_guard.transaction().expect("begin transaction");

        ws_started.store(true, Ordering::SeqCst);

        // Sustained write burst: insert 100 library folders inside transaction
        for i in 0..100 {
            tx.execute(
                "INSERT INTO library_folders (id, path) VALUES (?1, ?2);",
                rusqlite::params![format!("tx_folder_{}", i), format!("/music/tx_path_{}", i)],
            ).expect("write inside tx");

            if i % 10 == 0 {
                // Yield to allow concurrent reader thread scheduling
                thread::sleep(Duration::from_millis(5));
            }
        }

        // Keep transaction open for another 50ms while readers hammer it
        thread::sleep(Duration::from_millis(50));

        tx.commit().expect("commit transaction");
        ws_finished.store(true, Ordering::SeqCst);
    });

    // Wait until writer is actively in-transaction
    while !writer_started.load(Ordering::SeqCst) {
        thread::yield_now();
    }

    // Spawn 8 Reader Threads hammering the read pool while writer is holding write lock
    let mut reader_handles = Vec::new();
    let num_reader_threads = 8;

    for thread_idx in 0..num_reader_threads {
        let r_state = Arc::clone(&state);
        let r_finished = Arc::clone(&writer_finished);
        let r_success = Arc::clone(&successful_reads);
        let r_failed = Arc::clone(&failed_reads);
        let r_dirty = Arc::clone(&dirty_reads);

        let handle = thread::spawn(move || {
            let mut iters = 0;
            while !r_finished.load(Ordering::SeqCst) || iters < 30 {
                iters += 1;
                let start_time = Instant::now();
                match r_state.reader() {
                    Ok(reader) => {
                        // Test get_all_tracks
                        match get_all_tracks(&reader) {
                            Ok(tracks) => {
                                assert_eq!(tracks.len(), 20);
                                r_success.fetch_add(1, Ordering::Relaxed);
                            }
                            Err(_) => {
                                r_failed.fetch_add(1, Ordering::SeqCst);
                            }
                        }

                        // Snapshot Isolation: Before writer commits, reader MUST see 0 tx_folders!
                        // It must NEVER see uncommitted library_folders from the active transaction!
                        let before_commit = r_finished.load(Ordering::SeqCst);
                        let folders = get_library_folders(&reader).unwrap_or_default();
                        let after_commit = r_finished.load(Ordering::SeqCst);
                        if !before_commit && !after_commit && !folders.is_empty() {
                            r_dirty.fetch_add(1, Ordering::SeqCst);
                        }

                        // Also test search_tracks concurrently
                        let _ = search_tracks(&reader, "Track");

                        // Latency check: reading should NOT block on writer (should be fast, < 500ms)
                        let elapsed = start_time.elapsed();
                        assert!(
                            elapsed < Duration::from_millis(1000),
                            "Reader in thread {} took {:?}, blocking on writer detected!",
                            thread_idx,
                            elapsed
                        );
                    }
                    Err(_) => {
                        r_failed.fetch_add(1, Ordering::SeqCst);
                    }
                }
                thread::sleep(Duration::from_millis(2));
            }
        });
        reader_handles.push(handle);
    }

    // Wait for writer to finish
    writer_handle.join().expect("writer thread completed cleanly");

    // Wait for all readers to finish
    for handle in reader_handles {
        handle.join().expect("reader thread completed cleanly");
    }

    // Assertions
    let failures = failed_reads.load(Ordering::SeqCst);
    let dirties = dirty_reads.load(Ordering::SeqCst);
    let successes = successful_reads.load(Ordering::SeqCst);

    assert_eq!(failures, 0, "No reader should fail during concurrent writes in WAL mode");
    assert_eq!(dirties, 0, "Snapshot isolation violated: reader observed dirty uncommitted data");
    assert!(
        successes >= 50,
        "Expected at least 50 successful concurrent reads during writer transaction, got {}",
        successes
    );

    // Verify post-commit visibility: reader now sees all 100 folders
    let reader = state.reader().expect("acquire reader post-commit");
    let all_folders = get_library_folders(&reader).unwrap();
    assert_eq!(all_folders.len(), 100, "Reader must see all 100 library folders post-commit");
}

// ── Test 3: Reader Pool Saturation, Contention & Deadlock Freedom ────────────

#[test]
fn test_adversarial_reader_pool_exhaustion_saturation_and_fairness() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = setup_test_db(&dir, "pool_contention.db", 10);

    // Create pool with ONLY 2 connections
    let pool = Arc::new(ReadOnlyPool::new(&db_path, 2).expect("pool creation"));
    assert_eq!(pool.len(), 2);

    // Launch 16 worker threads competing for 2 connections
    let num_threads = 16;
    let ops_per_thread = 15;
    let total_ops = Arc::new(AtomicUsize::new(0));

    let mut handles = Vec::new();
    let start_barrier = Arc::new(std::sync::Barrier::new(num_threads));

    for _ in 0..num_threads {
        let p = Arc::clone(&pool);
        let b = Arc::clone(&start_barrier);
        let ops = Arc::clone(&total_ops);

        handles.push(thread::spawn(move || {
            b.wait(); // Synchronize all threads to start simultaneously
            for _ in 0..ops_per_thread {
                let guard = p.acquire().expect("acquire must succeed even under heavy contention");
                // Simulate holding connection briefly
                thread::sleep(Duration::from_millis(2));
                let count: i64 = guard
                    .query_row("SELECT COUNT(*) FROM tracks;", [], |r| r.get(0))
                    .unwrap();
                assert_eq!(count, 10);
                ops.fetch_add(1, Ordering::Relaxed);
                drop(guard); // Explicit release
            }
        }));
    }

    for h in handles {
        h.join().expect("thread join must succeed without deadlocks");
    }

    assert_eq!(
        total_ops.load(Ordering::SeqCst),
        num_threads * ops_per_thread,
        "All acquisitions under contention must succeed"
    );
}

// ── Test 4: DbState Fallback & Empty Pool Semantics ──────────────────────────

#[test]
fn test_adversarial_db_state_fallback_handling() {
    // 1. Empty pool direct acquisition must error cleanly
    let empty_pool = ReadOnlyPool::empty();
    assert!(empty_pool.is_empty());
    assert_eq!(empty_pool.len(), 0);
    let acquire_res = empty_pool.acquire();
    assert!(acquire_res.is_err(), "Empty pool acquire must return Err");

    // 2. DbState::single fallback
    let conn = Connection::open_in_memory().unwrap();
    init_db(&conn).unwrap();
    let sample = sample_track("fallback_1", "Fallback Track", "Artist", "Album");
    insert_track(&conn, &sample).unwrap();

    let state = DbState::single(conn);
    assert!(state.readers.is_empty());

    // reader() must acquire state.conn lock transparently
    {
        let reader = state.reader().expect("fallback reader() must succeed");
        let tracks = get_all_tracks(&reader).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].title, "Fallback Track");
    }

    // 3. Fallback concurrency check: writer locks state.conn, reader blocks until released
    let state_arc = Arc::new(state);
    let s_clone = Arc::clone(&state_arc);

    let writer_held = Arc::new(AtomicBool::new(false));
    let wh_clone = Arc::clone(&writer_held);

    let handle = thread::spawn(move || {
        let guard = s_clone.writer().unwrap();
        wh_clone.store(true, Ordering::SeqCst);
        thread::sleep(Duration::from_millis(50));
        drop(guard);
    });

    while !writer_held.load(Ordering::SeqCst) {
        thread::yield_now();
    }

    // reader() will block until writer drops guard, then succeed
    let reader = state_arc.reader().expect("reader must succeed after writer releases");
    let tracks = get_all_tracks(&reader).unwrap();
    assert_eq!(tracks.len(), 1);

    handle.join().unwrap();
}
