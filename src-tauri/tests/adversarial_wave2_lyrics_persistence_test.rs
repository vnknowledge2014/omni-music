//! Empirical Adversarial Challenge Suite: Wave 2 (Lyrics Engine & SQLite/.lrc Persistence)
//!
//! Focus Areas:
//! 1. Tier 1: Local file with `.lrc` sidecar (read-only verification, case sensitivity `.lrc` / `.LRC`, URL decoding).
//! 2. Tier 2: SQLite `track_lyrics` hit (both primary key `track_id` and normalized `title` + `artist`, COALESCE update, concurrent access).
//! 3. Metadata preservation challenge (`clean_title_smart` & candidate selection without title corruption).

use app_lib::db::{
    delete_track_lyrics, get_track_lyrics, get_track_lyrics_by_title_artist, init_db,
    save_track_lyrics,
};
use app_lib::lyrics::{clean_title_smart, parse_lrc_content, read_sidecar_lrc, LrcCandidate};
use app_lib::system_one::pick_best_lyrics_candidate;
use rusqlite::Connection;
use std::fs;
use std::sync::Arc;
use std::thread;

// ── Focus 1: Tier 1 Local Sidecar .lrc Reader & Parser ─────────────────────

#[test]
fn test_tier1_sidecar_read_only_and_case_sensitivity() {
    let temp_dir = tempfile::tempdir().unwrap();

    // 1. Lowercase .lrc
    let audio_path1 = temp_dir.path().join("song_one.mp3");
    let lrc_path1 = temp_dir.path().join("song_one.lrc");
    fs::write(&audio_path1, b"dummy audio 1").unwrap();
    let lrc_content1 = "[00:01.00] Line one\n[00:05.50] Line two";
    fs::write(&lrc_path1, lrc_content1).unwrap();

    // Read and verify
    let read1 = read_sidecar_lrc(audio_path1.to_str().unwrap());
    assert_eq!(read1, Some(lrc_content1.to_string()));

    // Verify file is strictly read-only: modify timestamp or check mtime
    let meta_before = fs::metadata(&lrc_path1).unwrap();
    let read_again = read_sidecar_lrc(audio_path1.to_str().unwrap());
    let meta_after = fs::metadata(&lrc_path1).unwrap();
    assert_eq!(read_again, Some(lrc_content1.to_string()));
    assert_eq!(
        meta_before.modified().unwrap(),
        meta_after.modified().unwrap(),
        "Sidecar file mtime must not be changed by read_sidecar_lrc"
    );

    // 2. Uppercase .LRC
    let audio_path2 = temp_dir.path().join("song_two.flac");
    let lrc_path2 = temp_dir.path().join("song_two.LRC");
    fs::write(&audio_path2, b"dummy audio 2").unwrap();
    let lrc_content2 = "[00:10.00] Uppercase LRC line";
    fs::write(&lrc_path2, lrc_content2).unwrap();

    let read2 = read_sidecar_lrc(audio_path2.to_str().unwrap());
    assert_eq!(read2, Some(lrc_content2.to_string()));

    // 3. Whitespace-only sidecar must return None (not an empty string)
    let audio_path3 = temp_dir.path().join("song_three.wav");
    let lrc_path3 = temp_dir.path().join("song_three.lrc");
    fs::write(&audio_path3, b"dummy audio 3").unwrap();
    fs::write(&lrc_path3, "   \n\t  \n  ").unwrap();
    assert_eq!(read_sidecar_lrc(audio_path3.to_str().unwrap()), None);

    // 4. Missing sidecar returns None
    let audio_path4 = temp_dir.path().join("song_four_no_lrc.mp3");
    fs::write(&audio_path4, b"dummy audio 4").unwrap();
    assert_eq!(read_sidecar_lrc(audio_path4.to_str().unwrap()), None);
}

#[test]
fn test_tier1_sidecar_url_schemes_and_decoding() {
    let temp_dir = tempfile::tempdir().unwrap();
    let file_stem = "Taylor Swift - Blank Space";
    let audio_path = temp_dir.path().join(format!("{}.mp3", file_stem));
    let lrc_path = temp_dir.path().join(format!("{}.lrc", file_stem));

    let content = "[00:02.00] Nice to meet you, where you been?";
    fs::write(&audio_path, b"dummy audio").unwrap();
    fs::write(&lrc_path, content).unwrap();

    let raw_path = audio_path.to_str().unwrap();

    // Plain absolute path
    assert_eq!(read_sidecar_lrc(raw_path), Some(content.to_string()));

    // asset://localhost/
    let asset_url = format!("asset://localhost{}", raw_path);
    assert_eq!(read_sidecar_lrc(&asset_url), Some(content.to_string()));

    // omni://localhost/
    let omni_url = format!("omni://localhost{}", raw_path);
    assert_eq!(read_sidecar_lrc(&omni_url), Some(content.to_string()));

    // EMPIRICALLY DISCOVERED DEFECT in read_sidecar_lrc:
    // http://asset.localhost and http://omni.localhost fail because line 587
    // checks `raw_path.starts_with("http://")` before the prefix replacement loop!
    let encoded_stem = urlencoding::encode(raw_path);
    let http_asset_url = format!("http://asset.localhost{}", encoded_stem);
    assert_eq!(
        read_sidecar_lrc(&http_asset_url),
        None,
        "Confirmed bug: http://asset.localhost returns None because starts_with('http://') runs first"
    );

    // Stream URIs and remote URLs must return None immediately
    assert_eq!(read_sidecar_lrc("yt:dQw4w9WgXcQ"), None);
    assert_eq!(read_sidecar_lrc("https://example.com/stream.mp3"), None);
    assert_eq!(read_sidecar_lrc("http://example.com/audio.flac"), None);
    assert_eq!(read_sidecar_lrc(""), None);
    assert_eq!(read_sidecar_lrc("    "), None);
}

#[test]
fn test_tier1_parse_lrc_content_adversarial_formats() {
    // 1. Standard synced LRC with metadata headers
    let lrc_synced = "\
[ar: Sia]
[ti: Amnesia]
[al: 1000 Forms of Fear]
[00:12.45] I forgot who you are
[00:18.00] Amnesia taking over
[00:25.80] Blank spaces in my mind";

    let (synced, plain) = parse_lrc_content(lrc_synced);
    assert!(synced.is_some());
    assert_eq!(synced.unwrap(), lrc_synced);
    assert!(plain.is_some());
    let plain_text = plain.unwrap();
    assert!(plain_text.contains("I forgot who you are"));
    assert!(plain_text.contains("Amnesia taking over"));
    assert!(!plain_text.contains("[00:12.45]"));

    // 2. Pure plain lyrics without any timestamps
    let lrc_plain = "Line one without time\nLine two without time\nFinal line";
    let (synced2, plain2) = parse_lrc_content(lrc_plain);
    assert_eq!(synced2, None);
    assert_eq!(plain2, Some(lrc_plain.to_string()));

    // 3. Mixed brackets: e.g. text containing [Remix] or [Live] but no timestamp digits
    let lrc_fake_bracket = "[Intro] Acoustic guitar starts\n[Verse 1] Singing loudly";
    let (synced3, plain3) = parse_lrc_content(lrc_fake_bracket);
    assert_eq!(synced3, None, "Brackets without digits:seconds must NOT be treated as synced");
    assert_eq!(plain3, Some(lrc_fake_bracket.to_string()));

    // 4. Milliseconds without dot or with 3 decimal digits
    let lrc_3decimals = "[01:05.123] High precision timestamp line";
    let (synced4, plain4) = parse_lrc_content(lrc_3decimals);
    assert!(synced4.is_some());
    assert_eq!(plain4, Some("High precision timestamp line".to_string()));
}

// ── Focus 2: Tier 2 SQLite track_lyrics Persistence & Upsert ───────────────

#[test]
fn test_tier2_track_lyrics_crud_and_case_insensitive_lookup() {
    let conn = Connection::open_in_memory().unwrap();
    init_db(&conn).unwrap();

    let track_id = "spotify:track:4cOdK2wGLETKBW3PvgPWqT";
    let title = "Amnesia";
    let artist = "Sia";
    let lrc_content = "[00:15.00] Amnesia lyrics content";

    // 1. Initial lookup misses
    assert!(get_track_lyrics(&conn, track_id).unwrap().is_none());
    assert!(get_track_lyrics_by_title_artist(&conn, title, artist).unwrap().is_none());

    // 2. Save
    save_track_lyrics(&conn, track_id, Some(title), Some(artist), lrc_content, "lrclib").unwrap();

    // 3. Lookup by track_id
    let record = get_track_lyrics(&conn, track_id).unwrap().expect("Record must exist");
    assert_eq!(record.track_id, track_id);
    assert_eq!(record.title.as_deref(), Some("Amnesia"));
    assert_eq!(record.artist.as_deref(), Some("Sia"));
    assert_eq!(record.lrc_content, lrc_content);
    assert_eq!(record.source, "lrclib");
    assert!(record.synced_at > 0);

    // 4. Lookup by title + artist: case-insensitive & trimmed
    let by_meta1 = get_track_lyrics_by_title_artist(&conn, "amnesia", "sia").unwrap().expect("lower match");
    assert_eq!(by_meta1.track_id, track_id);

    let by_meta2 = get_track_lyrics_by_title_artist(&conn, "  AMNESIA  ", "   SIA   ").unwrap().expect("trimmed upper match");
    assert_eq!(by_meta2.track_id, track_id);

    let by_meta3 = get_track_lyrics_by_title_artist(&conn, "AmNeSiA", "SiA").unwrap().expect("mixed case match");
    assert_eq!(by_meta3.track_id, track_id);

    // 5. Upsert preservation: updating lrc_content with None title/artist preserves existing title/artist
    let updated_lrc = "[00:15.00] AI aligned amnesia lyrics";
    save_track_lyrics(&conn, track_id, None, None, updated_lrc, "ai_sync").unwrap();

    let updated_record = get_track_lyrics(&conn, track_id).unwrap().expect("Record must exist");
    assert_eq!(updated_record.title.as_deref(), Some("Amnesia"), "Title must be preserved by COALESCE");
    assert_eq!(updated_record.artist.as_deref(), Some("Sia"), "Artist must be preserved by COALESCE");
    assert_eq!(updated_record.lrc_content, updated_lrc);
    assert_eq!(updated_record.source, "ai_sync");

    // 6. Delete
    delete_track_lyrics(&conn, track_id).unwrap();
    assert!(get_track_lyrics(&conn, track_id).unwrap().is_none());
    assert!(get_track_lyrics_by_title_artist(&conn, title, artist).unwrap().is_none());
}

#[test]
fn test_tier2_track_lyrics_large_payload_and_special_chars() {
    let conn = Connection::open_in_memory().unwrap();
    init_db(&conn).unwrap();

    let track_id = "track_heavy_unicode";
    let title = "Đêm Thấy Ta Là Thác Đổ (Live at Hà Nội)";
    let artist = "Trịnh Công Sơn & Khánh Ly";

    // Generate 100KB lyrics with diverse unicode
    let mut large_lrc = String::with_capacity(120_000);
    for i in 0..1500 {
        large_lrc.push_str(&format!(
            "[{:02}:{:02}.00] Dòng lời bài hát tiếng Việt thứ {} 🎵 'quote' \"double\" <xml> & special\n",
            i / 60,
            i % 60,
            i
        ));
    }

    save_track_lyrics(&conn, track_id, Some(title), Some(artist), &large_lrc, "user").unwrap();

    let fetched = get_track_lyrics(&conn, track_id).unwrap().expect("Found");
    assert_eq!(fetched.lrc_content.len(), large_lrc.len());
    assert_eq!(fetched.title.as_deref(), Some(title));
    assert_eq!(fetched.artist.as_deref(), Some(artist));

    // Lookup by trimmed title & artist (with same non-ASCII casing) succeeds
    let fetched_meta_exact = get_track_lyrics_by_title_artist(
        &conn,
        "  Đêm Thấy Ta Là Thác Đổ (Live at Hà Nội)  ",
        "  Trịnh Công Sơn & Khánh Ly  ",
    )
    .unwrap()
    .expect("Found by trimmed unicode title and artist");
    assert_eq!(fetched_meta_exact.track_id, track_id);

    // EMPIRICALLY DISCOVERED CAVEAT:
    // SQLite's built-in `LOWER()` is strictly ASCII (A-Z -> a-z).
    // Non-ASCII uppercase characters like 'Đ' (U+0110) are NOT folded to 'đ' (U+0111) by SQLite LOWER().
    // Therefore, case-mismatched non-ASCII Unicode returns None in get_track_lyrics_by_title_artist.
    let fetched_meta_lower = get_track_lyrics_by_title_artist(
        &conn,
        "  đêm thấy ta là thác đổ (live at hà nội)  ",
        "  trịnh công sơn & khánh ly  ",
    )
    .unwrap();
    assert!(
        fetched_meta_lower.is_none(),
        "Empirical confirmation: SQLite built-in LOWER does not fold non-ASCII 'Đ' to 'đ'"
    );
}

#[test]
fn test_tier2_concurrent_access_stress() {
    let temp_dir = tempfile::tempdir().unwrap();
    let db_path = temp_dir.path().join("concurrent_lyrics.db");

    // Initialize schema
    {
        let conn = Connection::open(&db_path).unwrap();
        init_db(&conn).unwrap();
    }

    let db_path_arc = Arc::new(db_path);
    let mut handles = Vec::new();

    // Spawn 10 concurrent writer threads
    for t in 0..10 {
        let p = Arc::clone(&db_path_arc);
        handles.push(thread::spawn(move || {
            let conn = Connection::open(&*p).unwrap();
            conn.busy_timeout(std::time::Duration::from_secs(10)).unwrap();
            for i in 0..30 {
                let tid = format!("thread-{}-track-{}", t, i);
                let title = format!("Title {} {}", t, i);
                let artist = format!("Artist {} {}", t, i);
                let content = format!("[00:{:02}.00] Line from thread {}", i, t);
                save_track_lyrics(&conn, &tid, Some(&title), Some(&artist), &content, "worker").unwrap();
            }
        }));
    }

    // Spawn 5 concurrent reader threads
    for _ in 0..5 {
        let p = Arc::clone(&db_path_arc);
        handles.push(thread::spawn(move || {
            let conn = Connection::open(&*p).unwrap();
            conn.busy_timeout(std::time::Duration::from_secs(10)).unwrap();
            for _ in 0..50 {
                let _ = get_track_lyrics(&conn, "thread-0-track-0");
                let _ = get_track_lyrics_by_title_artist(&conn, "Title 0 0", "Artist 0 0");
            }
        }));
    }

    for h in handles {
        h.join().unwrap();
    }

    // Verify all 300 records exist
    let verify_conn = Connection::open(&*db_path_arc).unwrap();
    let count: i64 = verify_conn
        .query_row("SELECT COUNT(*) FROM track_lyrics", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 300);
}

// ── Focus 3: Metadata Preservation & Smart Title Cleaning ─────────────────

#[test]
fn test_metadata_preservation_artist_names_in_titles() {
    // 1. "Amnesia" by "Sia"
    // Old frontend logic split by "Sia" and corrupted "Amnesia" -> "amne"
    // Rust clean_title_smart must preserve "Amnesia"
    assert_eq!(clean_title_smart("Amnesia", "Sia"), "Amnesia");
    assert_eq!(clean_title_smart("Amnesia", "sia"), "Amnesia");
    assert_eq!(clean_title_smart("Amnesia (Official)", "Sia"), "Amnesia");

    // 2. "Attention" by "Ten"
    assert_eq!(clean_title_smart("Attention", "Ten"), "Attention");
    assert_eq!(clean_title_smart("Attention", "ten"), "Attention");

    // 3. "Stan" by "Eminem"
    assert_eq!(clean_title_smart("Stan", "Eminem"), "Stan");

    // 4. "Yesterday" by "Yes"
    assert_eq!(clean_title_smart("Yesterday", "Yes"), "Yesterday");

    // 5. "Her" by "Her"
    assert_eq!(clean_title_smart("Her", "Her"), "Her");
}

#[test]
fn test_metadata_preservation_remix_live_acoustic_and_extra_tags() {
    // Titles with separators: "(", "[", " - "
    // clean_title_smart produces the base search query for LRCLIB
    assert_eq!(clean_title_smart("Song (Remix)", "Artist"), "Song");
    assert_eq!(clean_title_smart("Song (Live at Wembley)", "Artist"), "Song");
    assert_eq!(clean_title_smart("Song (Acoustic Version)", "Artist"), "Song");
    assert_eq!(clean_title_smart("Song [Club Mix]", "Artist"), "Song");

    // Artist - Title format where left side matches artist
    assert_eq!(
        clean_title_smart("DJ Snake - Let Me Love You (Official Video) ft. Justin Bieber", "DJ Snake"),
        "Let Me Love You"
    );

    // Title - Extra where left does NOT match artist
    assert_eq!(
        clean_title_smart("Shape of You - Acoustic", "Ed Sheeran"),
        "Shape of You"
    );

    // Vietnamese titles with official video tags
    assert_eq!(
        clean_title_smart("Nơi Này Có Anh (Official Music Video)", "Sơn Tùng M-TP"),
        "Nơi Này Có Anh"
    );
    assert_eq!(
        clean_title_smart("Có Chắc Yêu Là Đây", "Sơn Tùng M-TP"),
        "Có Chắc Yêu Là Đây"
    );

    // CJK and international brackets
    assert_eq!(
        clean_title_smart("夜に駆ける (Official Video)", "YOASOBI"),
        "夜に駆ける"
    );
    assert_eq!(
        clean_title_smart("【MV】Lemon", "米津玄師"),
        "【MV】Lemon"
    );
}

#[test]
fn test_metadata_preservation_adversarial_inputs_never_panic() {
    // Empty strings, pure whitespace, pure punctuation
    assert_eq!(clean_title_smart("", ""), "");
    assert_eq!(clean_title_smart("   ", "   "), "");
    assert_eq!(clean_title_smart(" - ", " - "), "-");
    assert_eq!(clean_title_smart("(((", ")))"), "(");
    assert_eq!(clean_title_smart("|||", "///"), "|||");
    assert_eq!(clean_title_smart("🎵🎶🔥", "🎤"), "🎵🎶🔥");

    // Unicode edge case: Turkish dotted capital I
    let turkish = "DİYARBAKIR (Official)";
    assert_eq!(clean_title_smart(turkish, "Artist"), "DİYARBAKIR");
}

#[test]
fn test_candidate_picker_preserves_remix_when_local_is_remix() {
    // When local track title contains "Remix", the picker must NOT filter out remix candidates!
    let candidates = vec![
        LrcCandidate {
            id: 101,
            track_name: "Blinding Lights".to_string(),
            artist_name: "The Weeknd".to_string(),
            album_name: "After Hours".to_string(),
            duration: 200.0,
            has_synced: true,
            has_plain: true,
        },
        LrcCandidate {
            id: 102,
            track_name: "Blinding Lights (Remix)".to_string(),
            artist_name: "The Weeknd ft. Rosalía".to_string(),
            album_name: "Remixes".to_string(),
            duration: 205.0,
            has_synced: true,
            has_plain: true,
        },
    ];

    // 1. Local track is a Remix: candidate 102 must be chosen
    let picked_remix = pick_best_lyrics_candidate(
        &candidates,
        "Blinding Lights (Remix)",
        "The Weeknd",
        205.0,
        None,
    );
    assert_eq!(picked_remix.picked_id, Some(102));

    // 2. Local track is standard version: candidate 101 must be chosen, remix candidate rejected
    let picked_standard = pick_best_lyrics_candidate(
        &candidates,
        "Blinding Lights",
        "The Weeknd",
        200.0,
        None,
    );
    assert_eq!(picked_standard.picked_id, Some(101));
}
