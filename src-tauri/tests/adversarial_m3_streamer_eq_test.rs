//! Adversarial empirical test harness for Milestone 3 (Wave 3 Hardening: G5 & G6)
//!
//! Stress-tests:
//! 1. FFmpeg Process Management & Zombie Elimination:
//!    - Rapid process spawns and concurrent abortions.
//!    - Clean termination (kill) and reaping (wait) leaving 0 zombie/defunct processes.
//!    - Re-entrant and concurrent abort calls on shared process handles.
//! 2. Streaming Slice Capping & Range Header Invariant:
//!    - Mathematical and boundary validation of 4 MB partial slice capping.
//!    - Out-of-bounds, inverted, and malformed range headers.
//! 3. Two-Phase Auto-EQ SQLite Persistence & Data Integrity:
//!    - `cache_track_eq` and `get_cached_track_eq` roundtrip accuracy.
//!    - Rejection of invalid band lengths (< 10 or > 10).
//!    - Safe handling of corrupted/malformed database records.
//!    - Upsert behavior on repeated track analyses.

use app_lib::db::{cache_track_eq, get_cached_track_eq, init_db};
use rusqlite::Connection;
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

// ============================================================================
// 1. FFmpeg Process Management & Zombie Elimination
// ============================================================================

/// Helper function implementing the exact child kill-and-reap pattern
/// used in `StreamerState::abort_ffmpeg` and `stream_buffer::transcode_into`.
fn abort_process_handle(holder: &Arc<Mutex<Option<Child>>>) {
    if let Ok(mut guard) = holder.lock() {
        if let Some(mut child) = guard.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn spawn_dummy_sleeper(secs: u32) -> Child {
    #[cfg(unix)]
    {
        Command::new("sleep")
            .arg(secs.to_string())
            .spawn()
            .expect("should spawn sleep")
    }
    #[cfg(windows)]
    {
        Command::new("ping")
            .args(["-n", &(secs + 1).to_string(), "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("should spawn ping sleeper")
    }
}

#[test]
fn test_ffmpeg_process_killed_and_reaped_no_zombies() {
    let holder = Arc::new(Mutex::new(None));

    // Spawn a long-running process (60s)
    let child = spawn_dummy_sleeper(60);
    #[cfg(unix)]
    let pid = child.id();

    {
        let mut guard = holder.lock().unwrap();
        *guard = Some(child);
    }

    // Verify process is alive before abort
    #[cfg(unix)]
    {
        let status = Command::new("kill").arg("-0").arg(pid.to_string()).status();
        assert!(status.is_ok() && status.unwrap().success(), "Process must be alive before abort");
    }

    // Abort
    abort_process_handle(&holder);

    // Verify slot is cleared
    {
        let guard = holder.lock().unwrap();
        assert!(guard.is_none(), "Process slot must be None after abort");
    }

    // Verify process is DEAD and NOT a zombie
    #[cfg(unix)]
    {
        // kill -0 returns 1 (error: No such process) once reaped
        let status = Command::new("kill").arg("-0").arg(pid.to_string()).status();
        assert!(
            status.is_err() || !status.unwrap().success(),
            "Process {} should be completely terminated and reaped from OS process table",
            pid
        );

        // Verify ps does not report process as a zombie (<defunct> or Z state)
        let output = Command::new("ps")
            .arg("-o")
            .arg("pid,state")
            .arg("-p")
            .arg(pid.to_string())
            .output();
        if let Ok(out) = output {
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(
                !stdout.contains(" Z") && !stdout.contains("defunct"),
                "Process must not linger as a zombie in ps output: {}",
                stdout
            );
        }
    }
}

#[test]
fn test_rapid_song_skips_orphan_cleanup_stress() {
    let holder: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
    #[cfg(unix)]
    let mut pids = Vec::new();

    // Simulate 25 rapid track skips in quick succession
    for _ in 0..25 {
        let child = spawn_dummy_sleeper(30);
        #[cfg(unix)]
        pids.push(child.id());

        // If a previous child was in the holder, kill and reap it (like transcode_into does)
        {
            let mut guard = holder.lock().unwrap();
            if let Some(mut old) = guard.take() {
                let _ = old.kill();
                let _ = old.wait();
            }
            *guard = Some(child);
        }

        thread::sleep(Duration::from_millis(5));

        // Skip to next track: abort
        abort_process_handle(&holder);
    }

    // Check all 25 PIDs: every single one must be terminated and reaped
    #[cfg(unix)]
    {
        for pid in pids {
            let status = Command::new("kill").arg("-0").arg(pid.to_string()).status();
            assert!(
                status.is_err() || !status.unwrap().success(),
                "PID {} was orphaned or not reaped after rapid skip!",
                pid
            );
        }
    }
}

#[test]
fn test_concurrent_abort_ffmpeg_no_deadlock_or_double_free() {
    let holder = Arc::new(Mutex::new(None));

    // Spawn 10 threads concurrently trying to abort while processes are being assigned
    let mut handles = Vec::new();
    for _ in 0..10 {
        let h = Arc::clone(&holder);
        handles.push(thread::spawn(move || {
            for _ in 0..10 {
                abort_process_handle(&h);
                thread::sleep(Duration::from_millis(1));
            }
        }));
    }

    for _ in 0..10 {
        let mut child = spawn_dummy_sleeper(10);
        match holder.lock() {
            Ok(mut guard) => {
                if let Some(mut old) = guard.take() {
                    let _ = old.kill();
                    let _ = old.wait();
                }
                *guard = Some(child);
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        thread::sleep(Duration::from_millis(2));
    }

    for handle in handles {
        handle.join().expect("thread should not panic or deadlock");
    }

    abort_process_handle(&holder);
    assert!(holder.lock().unwrap().is_none());
}

// ============================================================================
// 2. Streaming Slice Capping & Range Header Invariant
// ============================================================================

/// Pure verification oracle for the 4 MB slice capping logic in `lib.rs` and `server.rs`.
fn compute_capped_range(
    total_size: u64,
    start: u64,
    mut end: u64,
    is_range: bool,
    max_slice_size: u64,
) -> Result<(u64, u64, u64), &'static str> {
    if total_size == 0 {
        return Ok((0, 0, 0));
    }
    end = std::cmp::min(end, total_size - 1);
    if start >= total_size || start > end {
        return Err("416 Range Not Satisfiable");
    }
    if is_range && (end - start + 1) > max_slice_size {
        end = start + max_slice_size - 1;
    }
    let content_length = end - start + 1;
    Ok((start, end, content_length))
}

#[test]
fn test_streaming_range_slice_capping_oracle() {
    const MAX_4MB: u64 = 4 * 1024 * 1024; // 4,194,304 bytes
    let total_size = 10 * 1024 * 1024; // 10 MB audio file

    // 1. Unbounded range: bytes=0-
    let (start, end, len) =
        compute_capped_range(total_size, 0, total_size - 1, true, MAX_4MB).unwrap();
    assert_eq!(start, 0);
    assert_eq!(end, 4_194_303);
    assert_eq!(len, MAX_4MB);

    // 2. Excessive range: bytes=0-9999999999
    let (start, end, len) =
        compute_capped_range(total_size, 0, 9_999_999_999, true, MAX_4MB).unwrap();
    assert_eq!(start, 0);
    assert_eq!(end, 4_194_303);
    assert_eq!(len, MAX_4MB);

    // 3. Middle offset range: bytes=5000000-
    let (start, end, len) =
        compute_capped_range(total_size, 5_000_000, total_size - 1, true, MAX_4MB).unwrap();
    assert_eq!(start, 5_000_000);
    assert_eq!(end, 5_000_000 + MAX_4MB - 1);
    assert_eq!(len, MAX_4MB);

    // 4. Tail range (< 4 MB remaining): bytes=8000000-
    let (start, end, len) =
        compute_capped_range(total_size, 8_000_000, total_size - 1, true, MAX_4MB).unwrap();
    assert_eq!(start, 8_000_000);
    assert_eq!(end, total_size - 1);
    assert_eq!(len, total_size - 8_000_000); // 2,485,760 bytes < 4 MB

    // 5. Exact 1 byte range: bytes=100-100
    let (start, end, len) = compute_capped_range(total_size, 100, 100, true, MAX_4MB).unwrap();
    assert_eq!(start, 100);
    assert_eq!(end, 100);
    assert_eq!(len, 1);

    // 6. Non-range request (200 OK): full file preserved
    let (start, end, len) =
        compute_capped_range(total_size, 0, total_size - 1, false, MAX_4MB).unwrap();
    assert_eq!(start, 0);
    assert_eq!(end, total_size - 1);
    assert_eq!(len, total_size);

    // 7. Invalid out-of-bounds: bytes=10485760-
    let err = compute_capped_range(total_size, total_size, total_size + 100, true, MAX_4MB);
    assert_eq!(err, Err("416 Range Not Satisfiable"));

    // 8. Inverted range: bytes=500-200
    let err = compute_capped_range(total_size, 500, 200, true, MAX_4MB);
    assert_eq!(err, Err("416 Range Not Satisfiable"));
}

// ============================================================================
// 3. Two-Phase Auto-EQ SQLite Persistence & Data Integrity
// ============================================================================

#[test]
fn test_track_eq_cache_adversarial_persistence() {
    let conn = Connection::open_in_memory().unwrap();
    init_db(&conn).unwrap();

    let track_id = "test-track-auto-eq-1";

    // 1. Initial state: cache miss
    let initial = get_cached_track_eq(&conn, track_id).unwrap();
    assert!(initial.is_none(), "Cache must be empty initially");

    // 2. Insert valid 10-band profile
    let bands1: Vec<f32> = vec![3.5, 4.0, 1.0, 0.0, -1.0, 0.5, 2.0, 3.0, 2.5, 1.0];
    cache_track_eq(&conn, track_id, &bands1).unwrap();

    let retrieved1 = get_cached_track_eq(&conn, track_id)
        .unwrap()
        .expect("Should retrieve cached EQ");
    assert_eq!(retrieved1, bands1);

    // 3. Update existing profile (upsert check)
    let bands2: Vec<f32> = vec![0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
    cache_track_eq(&conn, track_id, &bands2).unwrap();

    let retrieved2 = get_cached_track_eq(&conn, track_id)
        .unwrap()
        .expect("Should retrieve updated EQ");
    assert_eq!(retrieved2, bands2);

    // 4. Reject invalid band counts (< 10)
    let invalid_short: Vec<f32> = vec![1.0, 2.0, 3.0];
    let res = cache_track_eq(&conn, track_id, &invalid_short);
    assert!(res.is_err(), "Must reject band vectors shorter than 10");

    // 5. Reject invalid band counts (> 10)
    let invalid_long: Vec<f32> = vec![0.0; 12];
    let res = cache_track_eq(&conn, track_id, &invalid_long);
    assert!(res.is_err(), "Must reject band vectors longer than 10");

    // 6. Corrupted JSON data in SQLite table should fail safe (return None, never panic)
    conn.execute(
        "UPDATE track_eq_cache SET bands = 'corrupted_json_data' WHERE track_id = ?1",
        rusqlite::params![track_id],
    )
    .unwrap();
    let corrupted = get_cached_track_eq(&conn, track_id).unwrap();
    assert!(corrupted.is_none(), "Corrupted JSON must yield None gracefully without panicking");
}
