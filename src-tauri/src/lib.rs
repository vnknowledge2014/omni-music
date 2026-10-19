//! Application entry point and Tauri wiring.
//!
//! This module is the **Imperative Shell**: it wires together the functional
//! core modules, manages Tauri state, and registers all commands.
//! Business logic lives in the `commands`, `db`, `scanner`, etc. modules.

mod agent;
pub mod app_settings;
mod audio_engine;
mod autoeq;
pub mod bpm;
mod commands;
pub mod db;
mod downloader;
mod eq;
pub mod error;
pub mod llm_client;
mod lyrics;
mod media_controls;
pub mod pairing;
pub mod playback_sync;
pub mod scanner;
pub mod secrets;
pub mod server;
pub mod server_dispatch;
mod shazam;
mod stream_buffer;
mod streamer;
mod worker;

use std::path::PathBuf;
use std::sync::Mutex;

use tauri::Manager;

use crate::audio_engine::AudioEngine;

/// Immutable app config used by background threads that need their own SQLite
/// connection (e.g. the filesystem watcher). WAL mode allows these connections
/// to coexist safely with the main `DbState` connection.
pub struct DbConfig {
    pub db_path: PathBuf,
}

/// Keeps the active filesystem watcher alive across commands. The watcher
/// owns a background thread; storing it in Tauri state prevents the thread
/// from being dropped.
pub struct WatcherState {
    pub watched_paths: Mutex<Vec<PathBuf>>,
    pub watcher: Mutex<Option<notify::RecommendedWatcher>>,
}

/// Stores any deep-link URL that arrived during cold start (before JS was ready).
pub struct PendingDeepLink {
    pub url: Mutex<Option<String>>,
}

/// Tauri command: frontend calls this on mount to check if a deep link launched the app.
#[tauri::command]
fn get_pending_deep_link(state: tauri::State<'_, PendingDeepLink>) -> Option<String> {
    state.url.lock().ok()?.take()
}

/// Directories the `omni://` protocol is allowed to serve files from.
///
/// Without this the handler would stream **any** file the process can read
/// (`omni://localhost/etc/passwd`, `~/.ssh/id_rsa`, ...). Because the webview
/// renders LLM-authored markdown, a prompt-injected `<img>` would otherwise be
/// an arbitrary-file-read plus exfiltration primitive.
/// Last known library folders, so the hot path never has to block on the DB.
static OMNI_LIBRARY_ROOTS: std::sync::OnceLock<Mutex<Vec<PathBuf>>> = std::sync::OnceLock::new();

fn omni_allowed_roots(app: &tauri::AppHandle) -> Vec<PathBuf> {
    let cache = OMNI_LIBRARY_ROOTS.get_or_init(|| Mutex::new(Vec::new()));

    let mut roots = Vec::new();
    if let Ok(dir) = app.path().app_data_dir() {
        roots.push(dir);
    }
    roots.push(std::env::temp_dir());

    // `try_lock` (not `lock`): this runs for every cover image, and blocking on
    // the shared SQLite mutex would stall artwork behind a long library scan.
    // On contention fall back to the folders we saw last time.
    let mut library_roots: Option<Vec<PathBuf>> = None;
    if let Some(db_state) = app.try_state::<db::DbState>() {
        if let Ok(conn) = db_state.conn.try_lock() {
            if let Ok(folders) = db::get_library_folders(&conn) {
                library_roots = Some(folders.into_iter().map(|(_, p)| PathBuf::from(p)).collect());
            }
        }
    }

    match library_roots {
        Some(fresh) => {
            if let Ok(mut cached) = cache.lock() {
                cached.clone_from(&fresh);
            }
            roots.extend(fresh);
        }
        None => {
            if let Ok(cached) = cache.lock() {
                roots.extend(cached.iter().cloned());
            }
        }
    }

    roots
        .into_iter()
        .filter_map(|r| std::fs::canonicalize(r).ok())
        .collect()
}

/// Resolve `raw_path` and verify it lives under one of the allowed roots.
/// Canonicalizing first means `..` segments and symlinks cannot escape a root.
fn omni_resolve_path(app: &tauri::AppHandle, raw_path: &str) -> Option<PathBuf> {
    let canonical = std::fs::canonicalize(raw_path).ok()?;
    if !canonical.is_file() {
        return None;
    }
    let roots = omni_allowed_roots(app);
    if roots.iter().any(|root| canonical.starts_with(root)) {
        Some(canonical)
    } else {
        log::warn!("omni:// denied out-of-scope path: {}", canonical.display());
        None
    }
}

/// Emit an event to BOTH hosts: the Tauri WebView and any connected browser.
///
/// Use this instead of `AppHandle::emit` for anything the UI reacts to,
/// otherwise web clients silently miss it.
/// Events that describe **this process's own native audio engine**, and are
/// therefore meaningless — and actively harmful — on any other host.
///
/// A browser is a separate playback device with its own `<audio>` element. When
/// these leaked to it over SSE the browser applied them as if they were its
/// own: `audio-position` (emitted every ~150ms) dragged the browser's progress
/// bar and play/pause button to whatever the desktop engine was doing, so a
/// desktop paused at 0:08 froze the browser at 0:08; and `audio-ended` made
/// every connected browser advance its *own* queue, so each device ended up on
/// a different next track.
pub fn is_host_local_event(event: &str) -> bool {
    matches!(
        event,
        "audio-position" | "audio-ended" | "audio-duration" | "audio-error"
    )
}

/// Emit to this process's WebView and, unless the event is host-local, to every
/// browser attached over SSE.
pub fn emit_all<S: serde::Serialize + Clone>(app: &tauri::AppHandle, event: &str, payload: S) {
    use tauri::Emitter;
    let _ = app.emit(event, payload.clone());
    if !is_host_local_event(event) {
        server::broadcast_event(app, event, &payload);
    }
}

/// Serve a local file with range support, restricted to the allowlisted roots.
///
/// Shared by the `omni://` protocol handler (Tauri WebView) and the HTTP
/// `/api/file` route (browser), so both hosts enforce exactly the same access
/// rules — there is no second, weaker path to the filesystem.
pub fn serve_local_file<T: AsRef<str>>(
    app: &tauri::AppHandle,
    raw_path: T,
    range_header: Option<&tauri::http::HeaderValue>,
) -> tauri::http::Response<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};

    let deny = |status: u16| {
        tauri::http::Response::builder()
            .status(status)
            .header("Access-Control-Allow-Origin", "null")
            .body(Vec::new())
            .unwrap()
    };

    let raw_path = raw_path.as_ref();
    let raw_path = if cfg!(windows) && raw_path.starts_with('/') {
        raw_path[1..].to_string()
    } else {
        raw_path.to_string()
    };

    // Only serve files inside the app's own directories / library folders.
    let file_path = match omni_resolve_path(app, &raw_path) {
        Some(p) => p,
        None => return deny(403),
    };

    let ext = file_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    // Whitelist media/image types only — never fall back to
    // application/octet-stream for an unknown extension.
    let content_type = match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "m4a" | "mp4" => "audio/mp4",
        "aac" => "audio/aac",
        "ogg" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        _ => return deny(415),
    };

    let mut file = match std::fs::File::open(&file_path) {
        Ok(f) => f,
        Err(e) => {
            log::warn!("failed to read '{}': {}", file_path.display(), e);
            return deny(404);
        }
    };

    let total_size = file.metadata().map(|m| m.len()).unwrap_or(0) as usize;

    let mut status_code = 200u16;
    let mut start = 0usize;
    let mut end = total_size.saturating_sub(1);

    // Parse a single byte range: "bytes=START-END", "bytes=START-" or
    // "bytes=-SUFFIX". Anything malformed is treated as "no range"
    // rather than producing a reversed/overflowing window.
    if let Some(range) = range_header.and_then(|v| v.to_str().ok()) {
        if let Some(spec) = range.trim().strip_prefix("bytes=") {
            let spec = spec.split(',').next().unwrap_or("").trim();
            if let Some((start_str, end_str)) = spec.split_once('-') {
                let (start_str, end_str) = (start_str.trim(), end_str.trim());
                if start_str.is_empty() {
                    if let Ok(n) = end_str.parse::<usize>() {
                        if n > 0 && total_size > 0 {
                            start = total_size.saturating_sub(n);
                            end = total_size - 1;
                            status_code = 206;
                        }
                    }
                } else if let Ok(s) = start_str.parse::<usize>() {
                    start = s;
                    if !end_str.is_empty() {
                        match end_str.parse::<usize>() {
                            Ok(e) => end = e,
                            Err(_) => return deny(416),
                        }
                    }
                    status_code = 206;
                }
            }
        }
    }

    if total_size == 0 {
        return tauri::http::Response::builder()
            .status(200)
            .header("Access-Control-Allow-Origin", "null")
            .header("Content-Type", content_type)
            .header("Accept-Ranges", "bytes")
            .header("Content-Length", "0")
            .body(Vec::new())
            .unwrap();
    }

    end = std::cmp::min(end, total_size - 1);
    // `start > end` (e.g. "bytes=5-2") previously underflowed
    // `end - start + 1` and tried to allocate ~2^64 bytes.
    if start >= total_size || start > end {
        return tauri::http::Response::builder()
            .status(416)
            .header("Content-Range", format!("bytes */{}", total_size))
            .header("Access-Control-Allow-Origin", "null")
            .body(Vec::new())
            .unwrap();
    }

    let chunk_size = end - start + 1;
    let mut chunk = Vec::with_capacity(chunk_size);
    if file.seek(SeekFrom::Start(start as u64)).is_err() {
        return deny(500);
    }
    if std::io::Read::by_ref(&mut file)
        .take(chunk_size as u64)
        .read_to_end(&mut chunk)
        .is_err()
    {
        return deny(500);
    }
    let actual_end = start + chunk.len().saturating_sub(1);

    tauri::http::Response::builder()
        .status(status_code)
        .header("Access-Control-Allow-Origin", "null")
        .header("Content-Type", content_type)
        .header("Accept-Ranges", "bytes")
        .header(
            "Content-Range",
            format!("bytes {}-{}/{}", start, actual_end, total_size),
        )
        .header("Content-Length", chunk.len().to_string())
        .body(chunk)
        .unwrap()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .register_uri_scheme_protocol("omni", |ctx, request| {
            let raw_path = urlencoding::decode(request.uri().path())
                .unwrap_or(std::borrow::Cow::Borrowed(request.uri().path()))
                .into_owned();
            serve_local_file(ctx.app_handle(), &raw_path, request.headers().get("Range"))
        })
        .setup(|app| {
            // Register pending deep link state FIRST so cold-start capture works
            app.manage(PendingDeepLink {
                url: Mutex::new(None),
            });

            let app_data_dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&app_data_dir)?;
            let db_path = app_data_dir.join("library.db");
            let conn = db::open_db(&db_path)?;

            app.manage(DbConfig {
                db_path: db_path.clone(),
            });

            let mut paths = Vec::new();
            if let Ok(folders) = db::get_library_folders(&conn) {
                paths = folders
                    .into_iter()
                    .map(|(_, path)| std::path::PathBuf::from(path))
                    .collect();
            }

            app.manage(db::DbState {
                conn: Mutex::new(conn),
            });

            worker::start_background_worker(app.handle().clone());

            if !paths.is_empty() {
                // Startup rescan: import any files added while the app was closed, and clean missing
                {
                    let db_path_clone = db_path.clone();
                    let paths_clone = paths.clone();
                    let app_handle_clone = app.handle().clone();
                    std::thread::spawn(move || {
                        let conn = match db::open_db(&db_path_clone) {
                            Ok(c) => c,
                            Err(e) => {
                                eprintln!("Startup rescan: failed to open DB: {}", e);
                                return;
                            }
                        };
                        for folder in &paths_clone {
                            match scanner::scan_library_path(folder) {
                                Ok(tracks) => {
                                    let mut imported = 0u32;
                                    for track in tracks {
                                        if db::insert_track(&conn, &track).is_ok() {
                                            imported += 1;
                                        }
                                    }
                                    if imported > 0 {
                                        eprintln!(
                                            "Startup rescan: imported {} new tracks from {:?}",
                                            imported, folder
                                        );
                                    }
                                }
                                Err(e) => eprintln!("Startup rescan error for {:?}: {}", folder, e),
                            }
                        }

                        // Clean missing tracks
                        let cleaned = db::clean_missing_tracks(&conn).unwrap_or(0);
                        if cleaned > 0 {
                            eprintln!("Startup rescan: cleaned {} missing tracks from DB", cleaned);
                        }

                        // Wait a moment for UI to be ready before emitting
                        std::thread::sleep(std::time::Duration::from_millis(1500));
                        // A startup rescan changes the library for every
                        // client, not just this window — a browser left open
                        // kept listing tracks the rescan had already removed.
                        crate::emit_all(
                            &app_handle_clone,
                            "metadata_fixed",
                            "startup_rescan_finished",
                        );
                    });
                }

                if let Ok(watcher) =
                    scanner::start_library_watcher(app.handle().clone(), paths.clone(), db_path)
                {
                    app.manage(WatcherState {
                        watcher: Mutex::new(Some(watcher)),
                        watched_paths: Mutex::new(paths),
                    });
                } else {
                    app.manage(WatcherState {
                        watcher: Mutex::new(None),
                        watched_paths: Mutex::new(paths),
                    });
                }
            } else {
                app.manage(WatcherState {
                    watcher: Mutex::new(None),
                    watched_paths: Mutex::new(Vec::new()),
                });
            }

            if cfg!(debug_assertions) {
                app.handle().plugin(
                    tauri_plugin_log::Builder::default()
                        .level(log::LevelFilter::Info)
                        .build(),
                )?;
            }
            // ── Native audio engine ──────────────────────────────────
            let engine = AudioEngine::start(app.handle().clone());
            app.manage(engine);

            // ── Streamer state (active yt-dlp download) ─────────────
            app.manage(streamer::StreamerState::new());
            app.manage(playback_sync::PlaybackSyncState::default());

            // ── Embedded HTTP API (loopback, or LAN if opted in) ─────
            if let Err(e) = server::start(app.handle().clone()) {
                log::warn!("HTTP API not started: {}", e);
            }

            // ── OS Media Controls ─────────────────────────────────────
            match media_controls::init(app.handle().clone()) {
                Ok(os_controls) => {
                    app.manage(os_controls);
                }
                Err(e) => {
                    log::warn!("Failed to init OS Media Controls: {}", e);
                }
            }

            // ── Deep Link cold-start capture ──────────────────────────
            // On macOS, when the app is launched via a URL scheme, the URL
            // arrives before the JS frontend is ready. We capture it here
            // and store it so the frontend can retrieve it via command.
            #[cfg(target_os = "macos")]
            {
                use tauri_plugin_deep_link::DeepLinkExt;
                if let Ok(Some(urls)) = app.deep_link().get_current() {
                    if let Some(first) = urls.first() {
                        let url_str = first.to_string();
                        eprintln!("[deep-link] Cold-start URL captured: {}", url_str);
                        if let Some(pending) = app.try_state::<PendingDeepLink>() {
                            if let Ok(mut url_guard) = pending.url.lock() {
                                *url_guard = Some(url_str);
                            }
                        }
                    }
                }
            }

            // Resolved stream URLs outlive the process — YouTube honours them
            // for hours, and re-deriving one costs ~2.8 s of extraction.
            if let Ok(dir) = app.path().app_data_dir() {
                let _ = std::fs::create_dir_all(&dir);
                streamer::init_url_cache(&dir);
            }

            Ok(())
        })
        .on_window_event(|_app, event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                // Best-effort cleanup of temp stream files when a window closes.
                streamer::cleanup_temp_streams();
            }
        })
        .invoke_handler(tauri::generate_handler![
            // Library management
            db::global_search,
            commands::library::scan_folder,
            commands::library::import_files,
            commands::library::get_tracks,
            commands::library::search_tracks,
            commands::library::get_tracks_by_genre,
            commands::library::get_genres,
            commands::library::delete_track,
            commands::library::get_library_folders,
            commands::library::remove_library_folder,
            commands::library::batch_edit_metadata,
            // Albums & Artists
            commands::album_artist::get_albums,
            commands::album_artist::get_album_tracks,
            commands::album_artist::get_artists,
            commands::album_artist::get_artist_tracks,
            // Playlists & Favorites
            commands::playlist::get_playlists,
            commands::playlist::get_playlist_tracks,
            commands::playlist::create_playlist,
            commands::playlist::update_playlist,
            commands::playlist::delete_playlist,
            commands::playlist::add_track_to_playlist,
            commands::playlist::remove_track_from_playlist,
            commands::playlist::toggle_favorite,
            commands::playlist::increment_play_count,
            commands::playlist::get_favorite_tracks,
            // Playback history & Spaces
            commands::playback::get_daily_mix,
            commands::playback::get_focus_space,
            commands::playback::get_workout_space,
            commands::playback::get_relax_space,
            commands::playback::get_playback_history,
            commands::playback::get_similar_track,
            commands::playback::resolve_stream_matches,
            // Audio engine
            commands::audio::audio_play,
            commands::audio::prefetch_stream,
            commands::audio::audio_switch_source,
            commands::audio::audio_pause,
            commands::audio::audio_resume,
            commands::audio::audio_stop,
            commands::audio::audio_seek,
            commands::audio::audio_set_volume,
            commands::audio::audio_set_eq_band,
            commands::audio::get_eq_presets,
            commands::audio::delete_eq_preset,
            commands::audio::save_eq_preset,
            // AI analysis
            commands::ai::analyze_track,
            commands::ai::analyze_eq,
            // Window & OS controls
            commands::window::set_mini_player,
            commands::window::update_os_metadata,
            commands::window::update_os_playback_state,
            // Download & Lyrics
            downloader::download_youtube,
            downloader::fix_metadata,
            downloader::search_youtube,
            lyrics::fetch_lyrics,
            lyrics::align_lyrics_with_ai,
            // Streaming
            streamer::stream_youtube_search,
            streamer::youtube_mix,
            streamer::insert_stream_track,
            streamer::convert_stream_to_download,
            // Agent
            agent::agent_chat,
            agent::get_chat_session,
            agent::save_agent_message,
            agent::process_download_followup,
            // Memory
            commands::memory::get_agent_memories,
            commands::memory::add_agent_memory,
            commands::memory::delete_agent_memory,
            commands::memory::clear_agent_memories,
            // Shazam
            shazam::shazam_recognize,
            shazam::shazam_stop,
            // Secrets (OS keychain)
            secrets::set_api_key,
            secrets::has_api_key,
            secrets::clear_api_key,
            // HTTP API handshake
            // Cross-device playback (Spotify-Connect style)
            playback_sync::publish_playback_state,
            playback_sync::get_playback_state,
            playback_sync::send_remote_command,
            app_settings::get_agent_settings,
            app_settings::set_agent_settings,
            app_settings::set_lan_access,
            server::get_server_info,
            server::open_web_ui,
            pairing::start_pairing_cmd,
            pairing::list_paired_devices_cmd,
            pairing::revoke_paired_device_cmd,
            // Deep link
            get_pending_deep_link,
            // Siri
            commands::siri::install_siri_shortcut,
            // worker
            worker::fingerprint_stream,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod host_local_event_tests {
    use super::is_host_local_event;

    /// The bug: the native engine's own progress and end-of-track signals were
    /// broadcast to every browser, which then acted on them as if it were the
    /// device making sound.
    #[test]
    fn native_engine_events_stay_on_this_host() {
        assert!(is_host_local_event("audio-position"));
        assert!(is_host_local_event("audio-ended"));
        assert!(is_host_local_event("audio-duration"));
        assert!(is_host_local_event("audio-error"));
    }

    /// Cross-device state must still reach every browser, or mirroring stops
    /// working entirely.
    #[test]
    fn shared_session_events_are_still_broadcast() {
        for event in [
            "playback-state",
            "playback-remote-command",
            "library-updated",
            "download-progress",
            "shazam-state",
        ] {
            assert!(!is_host_local_event(event), "{} must reach browsers", event);
        }
    }
}
