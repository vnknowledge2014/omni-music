//! Album and artist query commands.

use crate::db::{self, Track};
use crate::error::lock_err;

#[tauri::command]
pub fn get_albums(state: tauri::State<'_, db::DbState>) -> Result<Vec<db::Album>, String> {
    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;
    db::get_albums(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_album_tracks(
    state: tauri::State<'_, db::DbState>,
    album_id: String,
) -> Result<Vec<Track>, String> {
    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;
    db::get_album_tracks(&conn, &album_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_artists(state: tauri::State<'_, db::DbState>) -> Result<Vec<db::Artist>, String> {
    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;
    db::get_artists(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_artist_tracks(
    state: tauri::State<'_, db::DbState>,
    artist_id: String,
) -> Result<Vec<Track>, String> {
    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;
    db::get_artist_tracks(&conn, &artist_id).map_err(|e| e.to_string())
}
