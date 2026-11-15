//! Empirical Adversarial Challenge Suite: Wave 3 (R3 Session Isolation, Unsolicited Call Prevention & YouTube Guard)
//!
//! Focus Areas:
//! 1. `validate_download_url`:
//!    - 11-char valid video IDs vs 10-char, 12-char, empty, special characters, unicode, path traversals.
//!    - Placeholder strings (e.g. `bittersweet_video_id_placeholder`, `dQw4w9WgXcQ_extra`, `abc`).
//!    - Playlist IDs (`list=PL...`), full URLs with various query parameters, tracking params, timestamps.
//! 2. Database session isolation:
//!    - `omni-a2a-default-session` as the ONLY session in DB -> `get_latest_chat_session_id` must return `None`.
//!    - Multiple user sessions and one `omni-a2a-default-session` -> `list_chat_sessions` must exclude it 100% of the time.
//!    - Timestamps ordering: A2A session receives newest message, user session must still be latest.
//! 3. Concurrency:
//!    - `AGENT_DOWNLOAD_SESSION_REGISTRY` concurrent registrations and claims under multi-threaded stress.

use app_lib::db::{
    create_chat_session, get_latest_chat_session_id, init_db, list_chat_sessions,
    save_chat_message, A2A_DEFAULT_SESSION_ID,
};
use rusqlite::Connection;
use std::sync::Arc;
use std::thread;

// ── Replicated validation logic under empirical test (mirroring src/agent.rs:1329-1405) ──

pub fn validate_download_url(url: &str) -> Result<(), String> {
    let raw = url.trim();
    if raw.is_empty() {
        return Err("URL is required".to_string());
    }

    let is_youtube = raw.contains("youtube.com") || raw.contains("youtu.be");
    let is_soundcloud = raw.contains("soundcloud.com");

    if !is_youtube && !is_soundcloud {
        return Err("Only YouTube and SoundCloud URLs are supported".to_string());
    }

    let lower = raw.to_ascii_lowercase();
    if lower.contains("placeholder")
        || lower.contains("fake_video_id")
        || lower.contains("bittersweet_video_id")
        || lower.contains("sample_id")
    {
        return Err(format!(
            "Invalid YouTube URL or placeholder video ID ('{}'). YouTube video IDs must be exactly 11 characters (matching regex ^[a-zA-Z0-9_-]{{11}}$) or contain a valid playlist 'list=' ID. Do not invent fake video IDs. Call 'search_youtube' first with track title and artist to find the real video ID.",
            raw
        ));
    }

    if is_youtube {
        lazy_static::lazy_static! {
            static ref YT_VIDEO_ID_RE: regex::Regex = regex::Regex::new(r"^[a-zA-Z0-9_-]{11}$").unwrap();
            static ref YT_PLAYLIST_ID_RE: regex::Regex = regex::Regex::new(r"^[a-zA-Z0-9_-]{12,}$").unwrap();
            static ref YT_PARAM_V_RE: regex::Regex = regex::Regex::new(r"[?&]v=([^&#]+)").unwrap();
            static ref YT_PARAM_LIST_RE: regex::Regex = regex::Regex::new(r"[?&]list=([^&#]+)").unwrap();
            static ref YOUTUBE_SHORT_RE: regex::Regex = regex::Regex::new(r"(?:youtu\.be/|youtube\.com/(?:embed|shorts|v)/)([^?&#/]+)").unwrap();
        }

        let mut has_valid_video = false;
        let mut has_valid_playlist = false;
        let mut candidate_id = String::new();

        if let Some(caps) = YT_PARAM_V_RE.captures(raw) {
            let vid = caps.get(1).map(|m| m.as_str()).unwrap_or("");
            candidate_id = vid.to_string();
            if YT_VIDEO_ID_RE.is_match(vid) && !vid.eq_ignore_ascii_case("placeholder") {
                has_valid_video = true;
            }
        } else if let Some(caps) = YOUTUBE_SHORT_RE.captures(raw) {
            let vid = caps.get(1).map(|m| m.as_str()).unwrap_or("");
            candidate_id = vid.to_string();
            if YT_VIDEO_ID_RE.is_match(vid) && !vid.eq_ignore_ascii_case("placeholder") {
                has_valid_video = true;
            }
        }

        if let Some(caps) = YT_PARAM_LIST_RE.captures(raw) {
            let list_id = caps.get(1).map(|m| m.as_str()).unwrap_or("");
            if candidate_id.is_empty() {
                candidate_id = list_id.to_string();
            }
            if YT_PLAYLIST_ID_RE.is_match(list_id) && !list_id.to_ascii_lowercase().contains("placeholder") {
                has_valid_playlist = true;
            }
        }

        if !has_valid_video && !has_valid_playlist {
            let reported_id = if !candidate_id.is_empty() {
                candidate_id
            } else {
                raw.to_string()
            };
            return Err(format!(
                "Invalid YouTube URL or placeholder video ID ('{}'). YouTube video IDs must be exactly 11 characters (matching regex ^[a-zA-Z0-9_-]{{11}}$) or contain a valid playlist 'list=' ID. Do not invent fake video IDs. Call 'search_youtube' first with track title and artist to find the real video ID.",
                reported_id
            ));
        }
    }

    Ok(())
}

// ── Replicated registry under concurrent test (mirroring src/downloader.rs:4-21) ──

lazy_static::lazy_static! {
    static ref TEST_AGENT_DOWNLOAD_SESSION_REGISTRY: std::sync::Mutex<std::collections::HashMap<String, String>> =
        std::sync::Mutex::new(std::collections::HashMap::new());
}

pub fn test_register_agent_download_session(url: &str, session_id: &str) {
    if let Ok(mut reg) = TEST_AGENT_DOWNLOAD_SESSION_REGISTRY.lock() {
        reg.insert(url.trim().to_string(), session_id.trim().to_string());
    }
}

pub fn test_take_agent_download_session(url: &str) -> Option<String> {
    if let Ok(mut reg) = TEST_AGENT_DOWNLOAD_SESSION_REGISTRY.lock() {
        reg.remove(url.trim())
    } else {
        None
    }
}

// ── Focus 1: Empirical Adversarial Testing of validate_download_url ──────────

#[test]
fn test_validate_download_url_valid_cases() {
    let valid_urls = [
        // Standard YouTube watch URLs
        "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
        "http://www.youtube.com/watch?v=dQw4w9WgXcQ",
        "https://youtube.com/watch?v=dQw4w9WgXcQ",
        "https://m.youtube.com/watch?v=dQw4w9WgXcQ",
        // Short URLs
        "https://youtu.be/dQw4w9WgXcQ",
        "http://youtu.be/dQw4w9WgXcQ",
        // Shorts & Embeds
        "https://www.youtube.com/shorts/dQw4w9WgXcQ",
        "https://www.youtube.com/embed/dQw4w9WgXcQ",
        "https://www.youtube.com/v/dQw4w9WgXcQ",
        // Query params with timestamps, tracking, etc.
        "https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=42s",
        "https://www.youtube.com/watch?v=dQw4w9WgXcQ&feature=shared",
        "https://www.youtube.com/watch?feature=shared&v=dQw4w9WgXcQ",
        "https://youtu.be/dQw4w9WgXcQ?si=tracking123&t=10",
        // Valid video with list parameter
        "https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=PLrAl54-5A_kI7c8iA_v4zV7VqZ_123456",
        // Playlist only URL
        "https://www.youtube.com/playlist?list=PLrAl54-5A_kI7c8iA_v4zV7VqZ_123456",
        "https://www.youtube.com/watch?list=PLrAl54-5A_kI7c8iA_v4zV7VqZ_123456",
        // Valid alphanumeric IDs with hyphens and underscores
        "https://www.youtube.com/watch?v=a-b_C123456",
        "https://youtu.be/____----123",
        // SoundCloud URLs
        "https://soundcloud.com/artist-name/track-title",
        "https://m.soundcloud.com/user/sets/playlist-name",
    ];

    for url in &valid_urls {
        assert!(
            validate_download_url(url).is_ok(),
            "URL should be valid: {}",
            url
        );
    }
}

#[test]
fn test_validate_download_url_rejects_placeholders_and_malformed() {
    let invalid_urls = [
        // Empty and whitespace
        ("", "URL is required"),
        ("   ", "URL is required"),
        // Non-supported domains
        ("https://vimeo.com/12345678", "Only YouTube and SoundCloud URLs are supported"),
        ("https://spotify.com/track/123", "Only YouTube and SoundCloud URLs are supported"),
        ("https://example.com/music.mp3", "Only YouTube and SoundCloud URLs are supported"),
        // Placeholders in full URL or query
        ("https://www.youtube.com/watch?v=bittersweet_video_id_placeholder", "placeholder"),
        ("https://www.youtube.com/watch?v=fake_video_id_12345", "placeholder"),
        ("https://www.youtube.com/watch?v=sample_id_12345", "placeholder"),
        ("https://youtu.be/placeholder", "placeholder"),
        // Wrong lengths for video ID
        ("https://www.youtube.com/watch?v=dQw4w9WgXc", "Invalid YouTube URL"),      // 10 chars
        ("https://www.youtube.com/watch?v=dQw4w9WgXcQQ", "Invalid YouTube URL"),    // 12 chars
        ("https://www.youtube.com/watch?v=abc", "Invalid YouTube URL"),             // 3 chars
        ("https://www.youtube.com/watch?v=", "Invalid YouTube URL"),                // 0 chars
        ("https://youtu.be/short", "Invalid YouTube URL"),
        ("https://youtu.be/waytoolongvideoid12345", "Invalid YouTube URL"),
        // Path traversals and special characters in video ID
        ("https://www.youtube.com/watch?v=../../etc/p", "Invalid YouTube URL"),
        ("https://www.youtube.com/watch?v=dQw4w9WgXc$", "Invalid YouTube URL"),
        ("https://www.youtube.com/watch?v=dQw4w9WgXc@", "Invalid YouTube URL"),
        ("https://www.youtube.com/watch?v=dQw4w9WgXc ", "Invalid YouTube URL"),
        // Unicode and emoji in video ID
        ("https://www.youtube.com/watch?v=dQw4w9WgXcă", "Invalid YouTube URL"),
        ("https://www.youtube.com/watch?v=dQw4w9WgXc🇻🇳", "Invalid YouTube URL"),
        // Invalid playlists
        ("https://www.youtube.com/playlist?list=short", "Invalid YouTube URL"),
        ("https://www.youtube.com/playlist?list=PL_placeholder", "placeholder"),
    ];

    for (url, expected_err_substring) in &invalid_urls {
        let res = validate_download_url(url);
        assert!(
            res.is_err(),
            "URL should be rejected: '{}', but got Ok(())",
            url
        );
        let err = res.unwrap_err();
        assert!(
            err.to_lowercase().contains(&expected_err_substring.to_lowercase()),
            "Error for '{}' was '{}', expected substring '{}'",
            url,
            err,
            expected_err_substring
        );
    }
}

// ── Focus 2: Empirical Testing of DB Session Isolation ───────────────────────

#[test]
fn test_db_session_isolation_single_a2a_session() {
    let conn = Connection::open_in_memory().unwrap();
    init_db(&conn).unwrap();

    // Condition A: Empty DB
    assert_eq!(
        get_latest_chat_session_id(&conn).unwrap(),
        None,
        "Empty DB must have no latest chat session"
    );
    assert_eq!(
        list_chat_sessions(&conn, 50).unwrap().len(),
        0,
        "Empty DB must list 0 chat sessions"
    );

    // Condition B: Only omni-a2a-default-session exists in DB
    create_chat_session(&conn, A2A_DEFAULT_SESSION_ID).unwrap();
    save_chat_message(
        &conn,
        A2A_DEFAULT_SESSION_ID,
        "user",
        "Stop player",
    )
    .unwrap();
    save_chat_message(
        &conn,
        A2A_DEFAULT_SESSION_ID,
        "agent",
        "Đã dừng nhạc cho bạn rồi nhé. ⏸️",
    )
    .unwrap();

    // get_latest_chat_session_id MUST still return None!
    let latest = get_latest_chat_session_id(&conn).unwrap();
    assert_eq!(
        latest, None,
        "When omni-a2a-default-session is the ONLY session, get_latest_chat_session_id MUST return None!"
    );

    // list_chat_sessions MUST be empty!
    let sessions = list_chat_sessions(&conn, 50).unwrap();
    assert_eq!(
        sessions.len(),
        0,
        "list_chat_sessions MUST NOT return omni-a2a-default-session even when it is the only session!"
    );
}

#[test]
fn test_db_session_isolation_multi_session_stress() {
    let conn = Connection::open_in_memory().unwrap();
    init_db(&conn).unwrap();

    // Insert 10 user sessions with messages
    for i in 1..=10 {
        let sid = format!("user-session-{}", i);
        create_chat_session(&conn, &sid).unwrap();
        save_chat_message(&conn, &sid, "user", &format!("Hello from user session {}", i)).unwrap();
        save_chat_message(&conn, &sid, "agent", &format!("Reply to user session {}", i)).unwrap();
    }

    // Now insert and spam omni-a2a-default-session with 50 messages
    create_chat_session(&conn, A2A_DEFAULT_SESSION_ID).unwrap();
    for i in 1..=50 {
        save_chat_message(
            &conn,
            A2A_DEFAULT_SESSION_ID,
            "user",
            &format!("Automated task {}", i),
        )
        .unwrap();
    }

    // Verify list_chat_sessions never includes omni-a2a-default-session across limits
    for limit in [1, 5, 10, 20, 50, 100] {
        let listed = list_chat_sessions(&conn, limit).unwrap();
        assert!(
            listed.iter().all(|s| s.id != A2A_DEFAULT_SESSION_ID),
            "list_chat_sessions with limit {} contained A2A session!",
            limit
        );
        let expected_count = 10_usize.min(limit as usize);
        assert_eq!(listed.len(), expected_count);
    }

    // Even though A2A session has the newest updated_at, get_latest_chat_session_id must return a user session
    let latest = get_latest_chat_session_id(&conn).unwrap().expect("should find a user session");
    assert_ne!(
        latest, A2A_DEFAULT_SESSION_ID,
        "get_latest_chat_session_id returned A2A session!"
    );
    assert!(
        latest.starts_with("user-session-"),
        "Expected user session, got: {}",
        latest
    );

    // Now create a NEW user session and write to it
    create_chat_session(&conn, "user-session-newest").unwrap();
    save_chat_message(&conn, "user-session-newest", "user", "I am the newest").unwrap();

    // Then update A2A session AFTER the newest user session
    save_chat_message(&conn, A2A_DEFAULT_SESSION_ID, "user", "A2A late message").unwrap();

    let latest_after = get_latest_chat_session_id(&conn).unwrap().expect("should find newest user session");
    assert_eq!(
        latest_after, "user-session-newest",
        "get_latest_chat_session_id must return the newest user session despite late A2A activity!"
    );
}

// ── Focus 3: Concurrency & Stress on AGENT_DOWNLOAD_SESSION_REGISTRY ─────────

#[test]
fn test_agent_download_session_registry_concurrency() {
    let num_threads = 16;
    let iterations_per_thread = 200;

    let handles: Vec<_> = (0..num_threads)
        .map(|thread_id| {
            thread::spawn(move || {
                for iter in 0..iterations_per_thread {
                    let url = format!("https://www.youtube.com/watch?v=vid_{:04}_{:04}", thread_id, iter);
                    let session_id = format!("session_{}_{}", thread_id, iter);

                    // Test registering with leading/trailing whitespace
                    let padded_url = format!("  {}  ", url);
                    test_register_agent_download_session(&padded_url, &session_id);

                    // Test claiming
                    let claimed = test_take_agent_download_session(&url);
                    assert_eq!(
                        claimed,
                        Some(session_id.clone()),
                        "Claimed session must match registered session"
                    );

                    // Second claim must return None (single claim / exactly-once)
                    let second_claim = test_take_agent_download_session(&url);
                    assert_eq!(second_claim, None, "Second claim must be None");
                }
            })
        })
        .collect();

    for h in handles {
        h.join().expect("Worker thread must not panic or deadlock");
    }

    // Test cross-thread racing: thread A registers, thread B races to claim
    let cross_iterations = 500;
    let shared_urls: Arc<Vec<String>> = Arc::new(
        (0..cross_iterations)
            .map(|i| format!("https://www.youtube.com/watch?v=race_{:07}", i))
            .collect(),
    );

    let urls_clone1 = Arc::clone(&shared_urls);
    let producer = thread::spawn(move || {
        for (i, url) in urls_clone1.iter().enumerate() {
            test_register_agent_download_session(url, &format!("race_session_{}", i));
        }
    });

    let urls_clone2 = Arc::clone(&shared_urls);
    let consumer = thread::spawn(move || {
        let mut claimed_count = 0;
        for url in urls_clone2.iter() {
            // Spin briefly until available or consumer passes
            for _ in 0..10 {
                if let Some(sid) = test_take_agent_download_session(url) {
                    assert!(sid.starts_with("race_session_"));
                    claimed_count += 1;
                    break;
                }
                thread::yield_now();
            }
        }
        claimed_count
    });

    producer.join().unwrap();
    let claimed_count = consumer.join().unwrap();
    assert!(claimed_count > 0, "Consumer should claim at least some items during concurrent race");

    // Clean up any remaining items
    for url in shared_urls.iter() {
        let _ = test_take_agent_download_session(url);
    }
}
