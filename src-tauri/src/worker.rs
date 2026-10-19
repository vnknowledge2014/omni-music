use crate::db::{DbState, SourceType, Track};
use rodio::{Decoder, Source};
use rusqlite::params;
use rusty_chromaprint::{match_fingerprints, Configuration, Fingerprinter};
use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use tauri::{AppHandle, Manager};
use tokio::time::{sleep, Duration};

const MAX_DECODE_SECONDS: usize = 30;

/// Seconds of matching audio required to treat two files as the same recording.
///
/// Only `MAX_DECODE_SECONDS` of audio is fingerprinted, so the old 10s bar meant
/// a shared intro/outro was enough to merge (and destroy) a distinct track.
pub(crate) const FINGERPRINT_MATCH_SECONDS: f32 = 25.0;

/// Maximum allowed difference in track length (seconds) for a fingerprint merge.
const FINGERPRINT_DURATION_TOLERANCE: i64 = 5;

pub fn start_background_worker(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            sleep(Duration::from_secs(5)).await;

            let db_state = match app.try_state::<DbState>() {
                Some(state) => state,
                None => continue,
            };

            let pending_tracks = match get_pending_tracks(&db_state) {
                Ok(tracks) => tracks,
                Err(e) => {
                    eprintln!("Worker error fetching tracks: {}", e);
                    continue;
                }
            };

            if pending_tracks.is_empty() {
                continue;
            }

            let total_pending = get_total_pending(&db_state).unwrap_or(0);
            let mut processed = 0;

            for track in pending_tracks {
                crate::emit_all(
                    &app,
                    "fingerprint-progress",
                    serde_json::json!({
                        "processed": processed,
                        "total": total_pending,
                        "current_track": track.title
                    }),
                );

                let track_clone = track.clone();
                let result = tokio::task::spawn_blocking(move || {
                    generate_fingerprint(&track_clone.file_path)
                })
                .await;

                let fingerprint_res = match result {
                    Ok(res) => res,
                    Err(_) => {
                        eprintln!("Worker task panicked");
                        continue;
                    }
                };

                let mut conn = match db_state.conn.lock() {
                    Ok(c) => c,
                    Err(poisoned) => poisoned.into_inner(),
                };
                let tx = match conn.transaction() {
                    Ok(tx) => tx,
                    Err(e) => {
                        eprintln!("Failed to start tx: {}", e);
                        continue;
                    }
                };

                match fingerprint_res {
                    Ok(fingerprint_json) => {
                        let new_fp: Vec<u32> =
                            serde_json::from_str(&fingerprint_json).unwrap_or_default();
                        let config = Configuration::preset_test2();

                        let mut existing_id_to_merge = None;

                        if !new_fp.is_empty() {
                            // Only rows whose length is already compatible can
                            // possibly match. Without this every pending track
                            // JSON-parsed the fingerprint of EVERY finished
                            // track — O(n^2) parses over the whole library.
                            let this_duration = track.duration as i64;
                            let mut stmt = match tx.prepare(
                                "SELECT id, fingerprint, duration FROM tracks
                                 WHERE fingerprint_status = 'done'
                                   AND fingerprint IS NOT NULL
                                   AND (?1 = 0 OR duration = 0
                                        OR ABS(duration - ?1) <= ?2)",
                            ) {
                                Ok(s) => s,
                                Err(e) => {
                                    eprintln!("Worker failed to prepare merge scan: {}", e);
                                    continue;
                                }
                            };

                            let mut rows = match stmt
                                .query(params![this_duration, FINGERPRINT_DURATION_TOLERANCE])
                            {
                                Ok(r) => r,
                                Err(e) => {
                                    eprintln!("Worker failed to run merge scan: {}", e);
                                    continue;
                                }
                            };
                            while let Ok(Some(row)) = rows.next() {
                                let (db_id, db_fp_str, db_duration) = match (
                                    row.get::<_, String>(0),
                                    row.get::<_, String>(1),
                                    row.get::<_, i64>(2),
                                ) {
                                    (Ok(a), Ok(b), Ok(c)) => (a, b, c),
                                    _ => continue,
                                };

                                // Belt-and-braces: SQL already filtered on this.
                                if this_duration > 0
                                    && db_duration > 0
                                    && (this_duration - db_duration).abs()
                                        > FINGERPRINT_DURATION_TOLERANCE
                                {
                                    continue;
                                }

                                if let Ok(db_fp) = serde_json::from_str::<Vec<u32>>(&db_fp_str) {
                                    if let Ok(segments) =
                                        match_fingerprints(&new_fp, &db_fp, &config)
                                    {
                                        let match_duration: f32 =
                                            segments.iter().map(|s| s.duration(&config)).sum();
                                        if match_duration >= FINGERPRINT_MATCH_SECONDS {
                                            existing_id_to_merge = Some(db_id);
                                            break;
                                        }
                                    }
                                }
                            }
                        }

                        if let Some(existing_id) = existing_id_to_merge {
                            let _ = tx.execute(
                                "UPDATE track_sources SET track_id = ?1 WHERE track_id = ?2",
                                params![&existing_id, &track.id],
                            );
                            // Re-point user data at the surviving row first — the
                            // DELETE below cascades and would otherwise silently
                            // drop the track from every playlist and from history.
                            let _ = tx.execute(
                                "UPDATE OR IGNORE playlist_tracks SET track_id = ?1 WHERE track_id = ?2",
                                params![&existing_id, &track.id],
                            );
                            let _ = tx.execute(
                                "UPDATE OR IGNORE playback_history SET track_id = ?1 WHERE track_id = ?2",
                                params![&existing_id, &track.id],
                            );
                            // Preserve a favourite flag / play count from the duplicate.
                            let _ = tx.execute(
                                "UPDATE tracks SET
                                    is_favorite = MAX(is_favorite,
                                        COALESCE((SELECT is_favorite FROM tracks WHERE id = ?2), 0)),
                                    play_count = play_count +
                                        COALESCE((SELECT play_count FROM tracks WHERE id = ?2), 0)
                                 WHERE id = ?1",
                                params![&existing_id, &track.id],
                            );
                            let _ =
                                tx.execute("DELETE FROM tracks WHERE id = ?1", params![&track.id]);
                            log::info!(
                                "Fingerprint merge: {} folded into {}",
                                track.id,
                                existing_id
                            );
                            crate::emit_all(&app, "audio-library-updated", ());
                        } else {
                            let _ = tx.execute(
                                "UPDATE tracks SET fingerprint = ?1, fingerprint_status = 'done' WHERE id = ?2",
                                params![&fingerprint_json, &track.id]
                            );
                            crate::emit_all(&app, "audio-library-updated", ());
                        }
                    }
                    Err(e) => {
                        eprintln!("Failed to fingerprint {}: {}", track.file_path, e);
                        let _ = tx.execute(
                            "UPDATE tracks SET fingerprint_status = 'failed' WHERE id = ?1",
                            params![&track.id],
                        );
                    }
                }

                let _ = tx.commit();
                processed += 1;
            }

            crate::emit_all(
                &app,
                "fingerprint-progress",
                serde_json::json!({
                    "processed": total_pending,
                    "total": total_pending,
                    "current_track": ""
                }),
            );
        }
    });
}

fn get_pending_tracks(db_state: &DbState) -> rusqlite::Result<Vec<Track>> {
    let conn = match db_state.conn.lock() {
        Ok(c) => c,
        Err(poisoned) => poisoned.into_inner(),
    };
    let mut stmt = conn.prepare(
        "SELECT id, title, file_path, duration
         FROM tracks 
         WHERE fingerprint_status = 'pending' 
         LIMIT 50",
    )?;

    let iter = stmt.query_map([], |row| {
        Ok(Track {
            id: row.get(0)?,
            title: row.get(1)?,
            artist: "".to_string(),
            album: "".to_string(),
            duration: row.get(3).unwrap_or(0),
            file_path: row.get(2)?,
            cover_url: "".to_string(),
            is_favorite: false,
            play_count: 0,
            genre: None,
            source_type: SourceType::File,
            video_id: None,
        })
    })?;

    let mut tracks = Vec::new();
    for t in iter {
        tracks.push(t?);
    }
    Ok(tracks)
}

fn get_total_pending(db_state: &DbState) -> rusqlite::Result<u32> {
    let conn = match db_state.conn.lock() {
        Ok(c) => c,
        Err(poisoned) => poisoned.into_inner(),
    };
    conn.query_row(
        "SELECT COUNT(*) FROM tracks WHERE fingerprint_status = 'pending'",
        [],
        |row| row.get(0),
    )
}

/// Shared with the downloader: the same acoustic identity that upgrades a
/// stream to a local file also decides whether a download is a duplicate.
pub(crate) fn generate_fingerprint(file_path: &str) -> Result<String, String> {
    let path = Path::new(file_path);
    if !path.exists() {
        return Err("File not found".to_string());
    }

    let file = File::open(path).map_err(|e| e.to_string())?;
    let reader = BufReader::new(file);
    let decoder = Decoder::new(reader).map_err(|e| e.to_string())?;

    let sample_rate = decoder.sample_rate();
    let channels = decoder.channels();

    let mut printer = Fingerprinter::new(&Configuration::preset_test2());
    printer
        .start(sample_rate, channels as u32)
        .map_err(|_| "Start error".to_string())?;

    let mut buffer = Vec::new();
    let max_samples = sample_rate as usize * channels as usize * MAX_DECODE_SECONDS;

    for sample in decoder.take(max_samples) {
        buffer.push(sample);
    }

    printer.consume(&buffer);
    printer.finish();

    let fingerprint_raw = printer.fingerprint();
    if fingerprint_raw.is_empty() {
        return Err("Empty fingerprint".to_string());
    }

    let fingerprint_json = serde_json::to_string(fingerprint_raw).map_err(|e| e.to_string())?;
    Ok(fingerprint_json)
}

use std::sync::Mutex;

/// video_id -> Some((local track id, local file path, offset seconds)), or
/// None when the analysis found no local match.
type StreamMatchCache = std::collections::HashMap<String, Option<(String, String, f64)>>;

lazy_static::lazy_static! {
    static ref CURRENT_STREAM_VID: Mutex<Option<String>> = Mutex::new(None);
    static ref PROCESSED_STREAMS: Mutex<StreamMatchCache> = Mutex::new(StreamMatchCache::new());
}

/// A previously-confirmed local match for a YouTube stream.
///
/// Returns the local track id as well as the path: without the id the caller
/// cannot re-point `currentTrack`, so play counts / favourites / lyrics would
/// keep being attributed to the *stream* row instead of the local track.
pub fn get_cached_stream_match(app: &AppHandle, video_id: &str) -> Option<(String, String)> {
    // Hydrate the in-memory cache from the persisted table so a restart does
    // not force another ~20s fingerprint analysis for an already-known match.
    let already_known = {
        let processed = match PROCESSED_STREAMS.lock() {
            Ok(p) => p,
            Err(poisoned) => poisoned.into_inner(),
        };
        processed.contains_key(video_id)
    };
    if !already_known {
        if let Some(db_state) = app.try_state::<DbState>() {
            if let Ok(conn) = db_state.conn.try_lock() {
                if let Ok(Some((track_id, file_path, offset))) =
                    crate::db::get_stream_match(&conn, video_id)
                {
                    if let Ok(mut processed) = PROCESSED_STREAMS.lock() {
                        processed.insert(video_id.to_string(), Some((track_id, file_path, offset)));
                    }
                }
            }
        }
    }

    let result = cached_match_from_memory(video_id);
    if result.is_none() {
        // The entry (if any) was evicted because its file vanished; drop the
        // persisted row too so it is not re-hydrated on the next call.
        if let Some(db_state) = app.try_state::<DbState>() {
            if let Ok(conn) = db_state.conn.try_lock() {
                let _ = crate::db::delete_stream_match(&conn, video_id);
            }
        }
    }
    result
}

/// In-memory half of [`get_cached_stream_match`], separated so it can be tested
/// without a live Tauri `AppHandle`.
///
/// Returns the local track id alongside the path: without the id the caller
/// cannot re-point `currentTrack`, so play counts / favourites / lyrics would
/// keep being attributed to the *stream* row instead of the local track.
fn cached_match_from_memory(video_id: &str) -> Option<(String, String)> {
    let mut processed = match PROCESSED_STREAMS.lock() {
        Ok(p) => p,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some(Some((local_id, local_file_path, _))) = processed.get(video_id) {
        if std::path::Path::new(local_file_path).exists() {
            return Some((local_id.clone(), local_file_path.clone()));
        }
        // The local file was deleted or moved since we cached it. Drop the
        // entry so the next play re-analyses instead of failing forever.
        log::info!(
            "Cached stream match for {} is stale ({} is gone) - re-analysing",
            video_id,
            local_file_path
        );
        processed.remove(video_id);
    }
    None
}

#[tauri::command]
pub async fn fingerprint_stream(app: tauri::AppHandle, video_id: String) -> Result<(), String> {
    {
        let processed = match PROCESSED_STREAMS.lock() {
            Ok(p) => p,
            Err(poisoned) => poisoned.into_inner(),
        };
        if processed.contains_key(&video_id) {
            // If already cached, audio_play will play it directly.
            // Emitting stream-upgrade-available here would restart the track unnecessarily.
            return Ok(());
        }
    }

    {
        let mut curr = match CURRENT_STREAM_VID.lock() {
            Ok(c) => c,
            Err(poisoned) => poisoned.into_inner(),
        };
        *curr = Some(video_id.clone());
    }

    if !crate::streamer::is_valid_video_id(&video_id) {
        return Err(format!("Invalid YouTube video id: {:?}", video_id));
    }
    let vid_clone = video_id.clone();
    let app_clone = app.clone();

    tauri::async_runtime::spawn(async move {
        let mut ready = false;
        let mut file_path: Option<std::path::PathBuf> = None;
        for _ in 0..40 {
            {
                let curr = match CURRENT_STREAM_VID.lock() {
                    Ok(c) => c,
                    Err(poisoned) => poisoned.into_inner(),
                };
                if curr.as_ref() != Some(&vid_clone) {
                    return;
                }
            }
            // The container is whatever YouTube served, so look it up each
            // time rather than assuming a fixed extension.
            if let Some(path) = crate::streamer::find_temp_stream(&vid_clone) {
                // Wait for the writer to finish. Decoding a file that is still
                // being appended to makes rodio panic inside Symphonia, and a
                // fingerprint taken from a truncated file would not match
                // anything anyway.
                let still_writing = crate::stream_buffer::lookup(&path).is_some();
                if !still_writing {
                    if let Ok(meta) = std::fs::metadata(&path) {
                        if meta.len() > 1024 * 500 {
                            file_path = Some(path);
                            ready = true;
                            break;
                        }
                    }
                }
            }
            tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;
        }

        if !ready {
            return;
        }

        let Some(file_path) = file_path else { return };
        let path_str = file_path.to_string_lossy().to_string();

        let fp_res = tokio::task::spawn_blocking(move || generate_fingerprint(&path_str)).await;

        {
            let curr = match CURRENT_STREAM_VID.lock() {
                Ok(c) => c,
                Err(poisoned) => poisoned.into_inner(),
            };
            if curr.as_ref() != Some(&vid_clone) {
                return;
            }
        }

        let fingerprint_json = match fp_res {
            Ok(Ok(json)) => json,
            _ => return,
        };

        let new_fp: Vec<u32> = serde_json::from_str(&fingerprint_json).unwrap_or_default();
        let config = Configuration::preset_test2();

        let db_state = match app_clone.try_state::<DbState>() {
            Some(state) => state,
            None => return,
        };

        let mut match_found = None;
        let mut match_offset = 0.0;

        {
            let conn = match db_state.conn.lock() {
                Ok(c) => c,
                Err(_) => return,
            };
            let mut stmt = match conn.prepare("SELECT id, fingerprint, file_path FROM tracks WHERE fingerprint_status = 'done' AND source_type != 'stream'") {
                Ok(s) => s,
                Err(_) => return,
            };

            let mut rows = match stmt.query([]) {
                Ok(r) => r,
                Err(_) => return,
            };
            while let Ok(Some(row)) = rows.next() {
                let (db_id, db_fp_str, db_file_path) = match (
                    row.get::<_, String>(0),
                    row.get::<_, String>(1),
                    row.get::<_, String>(2),
                ) {
                    (Ok(a), Ok(b), Ok(c)) => (a, b, c),
                    _ => continue,
                };
                if let Ok(db_fp) = serde_json::from_str::<Vec<u32>>(&db_fp_str) {
                    if let Ok(segments) = match_fingerprints(&new_fp, &db_fp, &config) {
                        let match_duration: f32 =
                            segments.iter().map(|s| s.duration(&config)).sum();
                        if match_duration >= FINGERPRINT_MATCH_SECONDS {
                            if let Some(longest) = segments.iter().max_by(|a, b| {
                                a.duration(&config)
                                    .partial_cmp(&b.duration(&config))
                                    .unwrap_or(std::cmp::Ordering::Equal)
                            }) {
                                let offset1 = longest.start1(&config);
                                let offset2 = longest.start2(&config);
                                match_offset = (offset2 - offset1) as f64;
                            }
                            match_found = Some((db_id, db_file_path));
                            break;
                        }
                    }
                }
            }
        }

        if let Some((local_id, local_file_path)) = match_found {
            if let Ok(mut processed) = PROCESSED_STREAMS.lock() {
                if processed.len() >= 512 {
                    processed.clear();
                }
                processed.insert(
                    vid_clone.clone(),
                    Some((local_id.clone(), local_file_path.clone(), match_offset)),
                );
            }
            // Persist so the next app launch skips the ~20s analysis entirely.
            if let Ok(conn) = db_state.conn.lock() {
                let _ = crate::db::save_stream_match(&conn, &vid_clone, &local_id, match_offset);
            }
            crate::emit_all(
                &app_clone,
                "stream-upgrade-available",
                serde_json::json!({
                    "stream_video_id": vid_clone,
                    "local_track_id": local_id,
                    "local_file_path": local_file_path,
                    "offset_seconds": match_offset
                }),
            );
            crate::emit_all(
                &app_clone,
                "omni-agent-system-response",
                serde_json::json!({
                    "role": "agent",
                    "content": "✨ Mình phát hiện bài hát này đã có sẵn trong thư viện nội bộ. Mình đã tự động chuyển sang phát bản Offline (chất lượng cao) cho bạn nhé!"
                }),
            );
        } else if let Ok(mut processed) = PROCESSED_STREAMS.lock() {
            // Bound the cache so a long listening session cannot grow it forever.
            if processed.len() >= 512 {
                processed.clear();
            }
            processed.insert(vid_clone.clone(), None);
        }
    });

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed(video_id: &str, track_id: &str, path: &str) {
        let mut p = PROCESSED_STREAMS.lock().unwrap();
        p.insert(
            video_id.to_string(),
            Some((track_id.to_string(), path.to_string(), 0.0)),
        );
    }

    #[test]
    fn test_cached_match_returns_track_id_and_path() {
        // A real file so the existence check passes.
        let f = tempfile::NamedTempFile::new().unwrap();
        let path = f.path().to_string_lossy().to_string();
        seed("vid_ok_1", "local-track-1", &path);

        let got = cached_match_from_memory("vid_ok_1");
        assert_eq!(got, Some(("local-track-1".to_string(), path)));
    }

    #[test]
    fn test_cached_match_self_heals_when_file_is_gone() {
        // Previously the cache handed back a dead path forever: playback failed
        // with "Cannot open file" on every replay and never re-analysed.
        let path = {
            let f = tempfile::NamedTempFile::new().unwrap();
            f.path().to_string_lossy().to_string()
        }; // file deleted here
        assert!(!std::path::Path::new(&path).exists());
        seed("vid_stale_1", "local-track-2", &path);

        assert_eq!(cached_match_from_memory("vid_stale_1"), None);

        // The dead entry must be evicted so the next play re-runs the analysis.
        let p = PROCESSED_STREAMS.lock().unwrap();
        assert!(
            !p.contains_key("vid_stale_1"),
            "stale entry must be removed so fingerprint_stream runs again"
        );
    }

    #[test]
    fn test_cached_match_unknown_video_is_none() {
        assert_eq!(cached_match_from_memory("vid_never_seen_xyz"), None);
    }

    #[test]
    fn test_negative_cache_entry_is_not_a_match() {
        {
            let mut p = PROCESSED_STREAMS.lock().unwrap();
            p.insert("vid_no_match_1".to_string(), None);
        }
        assert_eq!(cached_match_from_memory("vid_no_match_1"), None);
    }
}
