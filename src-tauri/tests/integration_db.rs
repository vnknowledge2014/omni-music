//! Integration tests: verify that higher-level workflows spanning multiple
//! modules work correctly when composed together.

use app_lib::db;

/// Helper: create a fresh in-memory DB.
fn test_db() -> rusqlite::Connection {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    db::init_db(&conn).unwrap();
    conn
}

/// Helper: make a test Track with the given seed.
fn make_track(seed: &str, genre: &str) -> db::Track {
    db::Track {
        id: db::stable_id(seed),
        title: format!("{} Song", seed),
        artist: format!("{} Artist", seed),
        album: format!("{} Album", seed),
        duration: 200,
        cover_url: String::new(),
        file_path: format!("/music/{}.mp3", seed),
        is_favorite: false,
        play_count: 0,
        genre: Some(genre.to_string()),
        source_type: db::SourceType::File,
        video_id: None,
        year: None,
    }
}

// ── Workflow: insert → search → verify ────────────────────────────────

#[test]
fn test_insert_and_search_workflow() {
    let conn = test_db();

    let track = make_track("integration", "Pop");
    db::insert_track(&conn, &track).unwrap();

    // Search should find it
    let results = db::search_tracks(&conn, "integration").unwrap();
    assert!(!results.is_empty(), "should find the inserted track");
    assert_eq!(results[0].id, track.id);
    assert_eq!(results[0].title, "integration Song");
}

// ── Workflow: insert → favorite → get favorites ───────────────────────

#[test]
fn test_favorite_workflow() {
    let conn = test_db();
    let track = make_track("fav_test", "Rock");
    db::insert_track(&conn, &track).unwrap();

    // Initially not a favorite
    let favs = db::get_favorite_tracks(&conn).unwrap();
    assert!(favs.is_empty());

    // Toggle on
    db::toggle_favorite(&conn, &track.id).unwrap();
    let favs = db::get_favorite_tracks(&conn).unwrap();
    assert_eq!(favs.len(), 1);
    assert_eq!(favs[0].title, "fav_test Song");

    // Toggle off
    db::toggle_favorite(&conn, &track.id).unwrap();
    let favs = db::get_favorite_tracks(&conn).unwrap();
    assert!(favs.is_empty());
}

// ── Workflow: insert multiple → playlist → remove ─────────────────────

#[test]
fn test_playlist_workflow() {
    let conn = test_db();

    // Insert 3 tracks
    let tracks: Vec<db::Track> = (0..3)
        .map(|i| make_track(&format!("pl_track_{}", i), "Pop"))
        .collect();
    for t in &tracks {
        db::insert_track(&conn, t).unwrap();
    }

    // Create playlist
    let playlist = db::Playlist {
        id: "pl_int".into(),
        name: "Integration Playlist".into(),
        description: Some("Test".into()),
        cover_url: String::new(),
        created_at: 1000,
    };
    db::insert_playlist(&conn, &playlist).unwrap();

    // Add all tracks
    for t in &tracks {
        db::add_track_to_playlist(&conn, "pl_int", &t.id).unwrap();
    }

    // Verify playlist contents
    let pt = db::get_playlist_tracks(&conn, "pl_int").unwrap();
    assert_eq!(pt.len(), 3);
    assert_eq!(pt[0].title, "pl_track_0 Song");
    assert_eq!(pt[2].title, "pl_track_2 Song");

    // Remove middle track (position 2, 1-indexed)
    db::remove_track_from_playlist(&conn, "pl_int", 2).unwrap();
    let pt = db::get_playlist_tracks(&conn, "pl_int").unwrap();
    assert_eq!(pt.len(), 2);
}

// ── Workflow: play count → history → daily mix ────────────────────────

#[test]
fn test_playback_stats_workflow() {
    let conn = test_db();
    let track = make_track("stats", "Electronic");
    db::insert_track(&conn, &track).unwrap();

    // Play 5 times
    for _ in 0..5 {
        db::increment_play_count(&conn, &track.id).unwrap();
    }

    // Check play count
    let all = db::get_all_tracks(&conn).unwrap();
    let found = all.iter().find(|t| t.id == track.id).unwrap();
    assert_eq!(found.play_count, 5);

    // History should have entries
    let history = db::get_playback_history(&conn).unwrap();
    assert!(!history.is_empty());

    // Daily mix should include our track
    let mix = db::get_daily_mix(&conn).unwrap();
    assert!(!mix.is_empty());
}

// ── Workflow: chat session → messages → memory ────────────────────────

#[test]
fn test_chat_memory_workflow() {
    let conn = test_db();

    // Create session
    db::create_chat_session(&conn, "int_session").unwrap();

    // Save messages
    db::save_chat_message(&conn, "int_session", "user", "Remember that I like jazz").unwrap();
    db::save_chat_message(&conn, "int_session", "assistant", "Got it!").unwrap();

    // Save agent memory
    db::add_agent_memory(&conn, "preference", "User preference: likes jazz music").unwrap();

    // Verify chat history
    let history = db::get_chat_history(&conn, "int_session", 10).unwrap();
    assert_eq!(history.len(), 2);

    // Verify memory search
    let memories = db::search_agent_memory(&conn, "jazz", 10).unwrap();
    assert!(!memories.is_empty());
    assert!(memories[0].contains("jazz"));
}

// ── Workflow: genre → AI spaces ───────────────────────────────────────

#[test]
fn test_genre_ai_space_workflow() {
    let conn = test_db();

    // Insert tracks with genres matching each space
    let test_data = [
        ("focus_1", "Lo-fi"),
        ("focus_2", "Classical"),
        ("workout_1", "Hip Hop"),
        ("workout_2", "EDM"),
        ("relax_1", "Jazz"),
        ("relax_2", "Ambient"),
    ];

    for (seed, genre) in &test_data {
        let track = make_track(seed, genre);
        db::insert_track(&conn, &track).unwrap();
    }

    // Each space should return relevant tracks
    let focus = db::get_focus_space(&conn).unwrap();
    assert!(!focus.is_empty(), "focus space should have tracks");

    let workout = db::get_workout_space(&conn).unwrap();
    assert!(!workout.is_empty(), "workout space should have tracks");

    let relax = db::get_relax_space(&conn).unwrap();
    assert!(!relax.is_empty(), "relax space should have tracks");
}

// ── Workflow: fingerprint match → batch resolve ───────────────────────

#[test]
fn test_batch_stream_match_resolution() {
    let conn = test_db();

    let local = make_track("cascada-miracle", "Dance");
    db::insert_track(&conn, &local).unwrap();

    // Three uploads of the same recording, one of them not yet fingerprinted.
    db::save_stream_match(&conn, "video_lyrics", &local.id, 0.0).unwrap();
    db::save_stream_match(&conn, "video_official", &local.id, 1.5).unwrap();

    let resolved = db::get_stream_matches(
        &conn,
        &[
            "video_lyrics".to_string(),
            "video_official".to_string(),
            "video_never_seen".to_string(),
        ],
    )
    .unwrap();

    assert_eq!(resolved.len(), 2, "unknown ids must simply be absent");
    assert!(resolved.iter().all(|(_, track_id)| track_id == &local.id));

    // An empty request must not build a `IN ()` statement.
    assert!(db::get_stream_matches(&conn, &[]).unwrap().is_empty());
}

#[test]
fn test_batch_stream_match_skips_deleted_tracks() {
    let conn = test_db();

    let local = make_track("deleted-later", "Pop");
    db::insert_track(&conn, &local).unwrap();
    db::save_stream_match(&conn, "video_orphan", &local.id, 0.0).unwrap();
    db::delete_track_by_path(&conn, &local.file_path).unwrap();

    let resolved = db::get_stream_matches(&conn, &["video_orphan".to_string()]).unwrap();
    assert!(
        resolved.is_empty(),
        "a match whose local file is gone must not resurface as a duplicate"
    );
}
