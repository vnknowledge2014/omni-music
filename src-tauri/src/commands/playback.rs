//! Playback history and AI-curated space commands.

use crate::db::{self, Track};
use crate::error::lock_err;

#[tauri::command]
pub fn get_daily_mix(state: tauri::State<'_, db::DbState>) -> Result<Vec<Track>, String> {
    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;
    db::get_daily_mix(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_focus_space(state: tauri::State<'_, db::DbState>) -> Result<Vec<Track>, String> {
    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;
    db::get_focus_space(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_workout_space(state: tauri::State<'_, db::DbState>) -> Result<Vec<Track>, String> {
    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;
    db::get_workout_space(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_relax_space(state: tauri::State<'_, db::DbState>) -> Result<Vec<Track>, String> {
    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;
    db::get_relax_space(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_playback_history(state: tauri::State<'_, db::DbState>) -> Result<Vec<Track>, String> {
    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;
    db::get_playback_history(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_similar_track(
    state: tauri::State<'_, db::DbState>,
    track_id: String,
) -> Result<Option<Track>, String> {
    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;
    db::get_similar_track(&conn, &track_id).map_err(|e| e.to_string())
}

/// Which of these YouTube videos are already known to be the same recording as
/// a local file.
///
/// Only reads the matches a previous fingerprint run confirmed — it never
/// starts an analysis, so a queue can ask about every entry it holds without
/// paying the ~20s-per-video cost. Returns `video_id -> local track id`.
#[tauri::command]
pub fn resolve_stream_matches(
    state: tauri::State<'_, db::DbState>,
    video_ids: Vec<String>,
) -> Result<std::collections::HashMap<String, String>, String> {
    if video_ids.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;
    let pairs = db::get_stream_matches(&conn, &video_ids).map_err(|e| e.to_string())?;
    Ok(pairs.into_iter().collect())
}
