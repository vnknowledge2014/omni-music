//! Playlist CRUD and favorites commands.

use crate::db::{self, Track};
use crate::error::lock_err;

#[tauri::command]
pub fn get_playlists(state: tauri::State<'_, db::DbState>) -> Result<Vec<db::Playlist>, String> {
    let conn = state.reader().map_err(|e| e.to_string())?;
    db::get_playlists(&conn).map_err(|e| e.to_string())
}

fn resolve_playlist_cover_input(app: &tauri::AppHandle, cover_url: Option<String>) -> Option<String> {
    match cover_url {
        Some(url) if !url.trim().is_empty() => Some(download_and_save_playlist_cover(app, &url)),
        Some(_) => Some(String::new()),
        None => None,
    }
}

#[tauri::command]
pub fn create_playlist(
    app: tauri::AppHandle,
    state: tauri::State<'_, db::DbState>,
    name: String,
    description: Option<String>,
    cover_url: Option<String>,
) -> Result<(), String> {
    // Download remote cover art BEFORE locking the global DB writer mutex so slow
    // network I/O never stalls concurrent database readers/writers or tokio workers.
    let final_cover = resolve_playlist_cover_input(&app, cover_url).unwrap_or_default();

    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| "System clock error".to_string())?;

    // Second-granularity hashing meant two playlists created in the same second
    // with the same name produced the same id — and `insert_playlist` uses
    // INSERT OR REPLACE, so the first one was silently destroyed.
    let id = uuid::Uuid::new_v4().to_string();

    let playlist = db::Playlist {
        id,
        name,
        description,
        cover_url: final_cover,
        created_at: now.as_secs() as i64,
    };
    db::insert_playlist(&conn, &playlist).map_err(|e| e.to_string())?;
    crate::emit_all(&app, "playlist-updated", playlist.id);
    Ok(())
}

#[tauri::command]
pub fn update_playlist(
    app: tauri::AppHandle,
    state: tauri::State<'_, db::DbState>,
    id: String,
    name: String,
    description: Option<String>,
    cover_url: Option<String>,
) -> Result<(), String> {
    // Download remote cover art BEFORE acquiring the SQLite connection lock.
    let resolved_cover = resolve_playlist_cover_input(&app, cover_url);

    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;

    let final_cover = match resolved_cover {
        Some(url) => url,
        None => crate::db::get_playlists(&conn)
            .unwrap_or_default()
            .into_iter()
            .find(|p| p.id == id)
            .map(|p| p.cover_url)
            .unwrap_or_default(),
    };

    let res = db::update_playlist(&conn, &id, &name, description.as_deref(), &final_cover)
        .map_err(|e| e.to_string());
    if res.is_ok() {
        crate::emit_all(&app, "playlist-updated", id.clone());
    }
    res
}

#[tauri::command]
pub fn delete_playlist(
    app: tauri::AppHandle,
    state: tauri::State<'_, db::DbState>,
    playlist_id: String,
) -> Result<(), String> {
    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;
    db::delete_playlist(&conn, &playlist_id).map_err(|e| e.to_string())?;
    // Every other device is showing a playlist that no longer exists. Adding
    // and removing tracks already announced themselves; creating, renaming and
    // deleting did not, so those changes stayed on whichever machine made them
    // until someone reloaded.
    crate::emit_all(&app, "playlist-updated", playlist_id);
    Ok(())
}

#[tauri::command]
pub fn get_playlist_tracks(
    state: tauri::State<'_, db::DbState>,
    playlist_id: String,
) -> Result<Vec<Track>, String> {
    let conn = state.reader().map_err(|e| e.to_string())?;
    db::get_playlist_tracks(&conn, &playlist_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn add_track_to_playlist(
    app: tauri::AppHandle,
    state: tauri::State<'_, db::DbState>,
    playlist_id: String,
    track_id: String,
) -> Result<(), String> {
    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;
    let res = db::add_track_to_playlist(&conn, &playlist_id, &track_id).map_err(|e| e.to_string());
    if res.is_ok() {
        crate::emit_all(&app, "playlist-updated", playlist_id);
    }
    res
}

#[allow(dead_code)]
#[tauri::command]
pub fn add_track_to_playlist_checked(
    app: tauri::AppHandle,
    state: tauri::State<'_, db::DbState>,
    playlist_id: String,
    track_id: String,
) -> Result<bool, String> {
    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;
    let res = db::add_track_to_playlist_checked(&conn, &playlist_id, &track_id).map_err(|e| e.to_string());
    if let Ok(true) = res {
        crate::emit_all(&app, "playlist-updated", playlist_id);
    }
    res
}

#[tauri::command]
pub fn remove_track_from_playlist(
    app: tauri::AppHandle,
    state: tauri::State<'_, db::DbState>,
    playlist_id: String,
    position: u32,
) -> Result<(), String> {
    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;
    let res =
        db::remove_track_from_playlist(&conn, &playlist_id, position).map_err(|e| e.to_string());
    if res.is_ok() {
        crate::emit_all(&app, "playlist-updated", playlist_id);
    }
    res
}

#[tauri::command]
pub fn toggle_favorite(
    app: tauri::AppHandle,
    state: tauri::State<'_, db::DbState>,
    track_id: String,
) -> Result<(), String> {
    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;
    db::toggle_favorite(&conn, &track_id).map_err(|e| e.to_string())?;
    crate::emit_all(&app, "favorites-updated", track_id);
    Ok(())
}

#[tauri::command]
pub fn increment_play_count(
    state: tauri::State<'_, db::DbState>,
    track_id: String,
) -> Result<(), String> {
    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;
    db::increment_play_count(&conn, &track_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_favorite_tracks(state: tauri::State<'_, db::DbState>) -> Result<Vec<Track>, String> {
    let conn = state.reader().map_err(|e| e.to_string())?;
    db::get_favorite_tracks(&conn).map_err(|e| e.to_string())
}

pub fn download_and_save_playlist_cover_in_dir(
    app_data_dir: &std::path::Path,
    url: &str,
) -> Result<String, String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed.starts_with("asset://localhost") {
        return Ok(trimmed.to_owned());
    }
    if !trimmed.starts_with("http://") && !trimmed.starts_with("https://") {
        return Err("cover_url must be an https:// image URL or asset:// cover path".to_owned());
    }

    // `fetch_remote_image` enforces http(s)-only, blocks private/loopback hosts
    // (SSRF), validates redirects, applies a timeout and caps the body size.
    let bytes = crate::downloader::fetch_remote_image(trimmed)?;

    let covers_dir = app_data_dir.join("covers");
    std::fs::create_dir_all(&covers_dir)
        .map_err(|e| format!("Cannot create covers dir: {e}"))?;

    let ext = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "png"
    } else if bytes.starts_with(b"GIF8") {
        "gif"
    } else if bytes.len() > 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        "webp"
    } else {
        "jpg"
    };
    let filepath = covers_dir.join(format!("{}.{}", uuid::Uuid::new_v4(), ext));

    std::fs::write(&filepath, &bytes).map_err(|e| format!("Failed to save playlist cover: {e}"))?;
    Ok(format!("asset://localhost{}", filepath.to_string_lossy()))
}

pub fn download_and_save_playlist_cover(app: &tauri::AppHandle, url: &str) -> String {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        // Already a local asset:// path (e.g. re-saving an unchanged playlist).
        return url.to_string();
    }

    let app_data_dir = match crate::effective_app_data_dir(app) {
        Ok(dir) => dir,
        Err(e) => {
            log::warn!("Cannot resolve app data dir for covers: {}", e);
            return String::new();
        }
    };
    match download_and_save_playlist_cover_in_dir(&app_data_dir, url) {
        Ok(saved) => saved,
        Err(e) => {
            log::warn!("Failed to download playlist cover {}: {}", url, e);
            String::new() // fall back to the placeholder
        }
    }
}
