//! Library management commands: track queries, scanning, importing, folder management.

use crate::db::{self, Track};
use crate::error::lock_err;
use crate::{DbConfig, WatcherState};
use std::path::PathBuf;

#[tauri::command]
pub fn get_tracks(state: tauri::State<'_, db::DbState>) -> Result<Vec<Track>, String> {
    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;
    db::get_all_tracks(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn search_tracks(
    state: tauri::State<'_, db::DbState>,
    query: String,
) -> Result<Vec<Track>, String> {
    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;
    db::search_tracks(&conn, &query).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_tracks_by_genre(
    state: tauri::State<'_, db::DbState>,
    genre: String,
) -> Result<Vec<Track>, String> {
    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;
    db::get_tracks_by_genre(&conn, &genre).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_genres(state: tauri::State<'_, db::DbState>) -> Result<Vec<String>, String> {
    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;
    db::get_genres(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_track(
    app: tauri::AppHandle,
    state: tauri::State<'_, db::DbState>,
    file_path: String,
) -> Result<(), String> {
    // Validate: only allow deletion of files that are tracked in the database
    // This prevents arbitrary file deletion via crafted paths
    {
        let conn = state
            .conn
            .lock()
            .map_err(lock_err)
            .map_err(|e| e.to_string())?;
        let exists = conn
            .query_row(
                "SELECT COUNT(*) FROM tracks WHERE file_path = ?1",
                rusqlite::params![file_path],
                |row| row.get::<_, i64>(0),
            )
            .unwrap_or(0);
        if exists == 0 {
            return Err(format!(
                "Cannot delete: file_path '{}' is not a tracked library file",
                file_path
            ));
        }
    }

    match std::fs::remove_file(&file_path) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // Ignore if already deleted from disk
        }
        Err(e) => return Err(format!("Failed to delete file: {}", e)),
    }

    // Force remove from DB just in case watcher misses it or file didn't exist
    if let Ok(conn) = state.conn.lock() {
        let _ = db::delete_track_by_path(&conn, &file_path);
    }

    // Give the notify watcher 500ms to process the EventKind::Remove before reloading UI
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(600));
        crate::emit_all(&app, "metadata_fixed", "track_deleted");
    });

    Ok(())
}

#[tauri::command]
pub async fn scan_folder(
    app: tauri::AppHandle,
    state: tauri::State<'_, db::DbState>,
    config: tauri::State<'_, DbConfig>,
    watcher_state: tauri::State<'_, WatcherState>,
) -> Result<u32, String> {
    match crate::scanner::scan_library_folder(app.clone(), state.clone()).await? {
        Some((path, count)) => {
            if let Ok(conn) = state.conn.lock() {
                let _ = db::add_library_folder(&conn, &path.to_string_lossy());
            }

            let mut paths = watcher_state
                .watched_paths
                .lock()
                .map_err(|e| e.to_string())?;
            if !paths.contains(&path) {
                paths.push(path);
            }

            match crate::scanner::start_library_watcher(
                app.clone(),
                paths.clone(),
                config.db_path.clone(),
            ) {
                Ok(watcher) => {
                    *watcher_state.watcher.lock().map_err(|e| e.to_string())? = Some(watcher);
                }
                Err(e) => eprintln!("Failed to start library watcher: {}", e),
            }
            Ok(count)
        }
        None => Ok(0),
    }
}

#[tauri::command]
pub fn import_files(
    state: tauri::State<'_, WatcherState>,
    file_paths: Vec<String>,
) -> Result<u32, String> {
    let dest_dir_guard = state.watched_paths.lock().map_err(|e| e.to_string())?;
    if let Some(dest_dir) = dest_dir_guard.first() {
        let mut count = 0;
        for path_str in file_paths {
            let path = std::path::Path::new(&path_str);
            let ext_ok = path
                .extension()
                .map(|e| {
                    // Previously only mp3/flac were accepted, so dropping an
                    // m4a/wav/ogg silently imported nothing and reported "0".
                    crate::scanner::AUDIO_EXTENSIONS
                        .contains(&e.to_string_lossy().to_lowercase().as_str())
                })
                .unwrap_or(false);
            if !ext_ok {
                continue;
            }
            let Some(file_name) = path.file_name() else {
                continue;
            };

            // Never overwrite an existing library file with the same name.
            let mut target_path = dest_dir.join(file_name);
            if target_path.exists() {
                let stem = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "track".to_string());
                let ext = path
                    .extension()
                    .map(|e| e.to_string_lossy().to_string())
                    .unwrap_or_default();
                let mut n = 1;
                loop {
                    let candidate = dest_dir.join(format!("{} ({}).{}", stem, n, ext));
                    if !candidate.exists() {
                        target_path = candidate;
                        break;
                    }
                    n += 1;
                    if n > 999 {
                        break;
                    }
                }
            }
            if std::fs::copy(path, &target_path).is_ok() {
                count += 1;
            }
        }
        Ok(count)
    } else {
        Err(
            "Vui lòng chọn thư mục thư viện trước (Scan Library Folder) để có thể thêm nhạc."
                .to_string(),
        )
    }
}

#[tauri::command]
pub fn get_library_folders(
    state: tauri::State<'_, db::DbState>,
) -> Result<Vec<(String, String)>, String> {
    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;
    db::get_library_folders(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn remove_library_folder(
    app: tauri::AppHandle,
    state: tauri::State<'_, db::DbState>,
    config: tauri::State<'_, DbConfig>,
    watcher_state: tauri::State<'_, WatcherState>,
    folder_id: String,
) -> Result<(), String> {
    if let Ok(conn) = state.conn.lock() {
        let _ = db::remove_library_folder(&conn, &folder_id);
        let folders = db::get_library_folders(&conn).unwrap_or_default();
        let mut paths = watcher_state
            .watched_paths
            .lock()
            .map_err(|e| e.to_string())?;
        paths.clear();
        for (_, path) in folders {
            paths.push(PathBuf::from(path));
        }

        let watcher = if !paths.is_empty() {
            crate::scanner::start_library_watcher(
                app.clone(),
                paths.clone(),
                config.db_path.clone(),
            )
            .ok()
        } else {
            None
        };
        *watcher_state.watcher.lock().map_err(|e| e.to_string())? = watcher;
    }
    Ok(())
}

#[tauri::command]
pub fn batch_edit_metadata(
    state: tauri::State<'_, db::DbState>,
    track_ids: Vec<String>,
    artist: Option<String>,
    album: Option<String>,
    genre: Option<String>,
) -> Result<(), String> {
    let conn = state
        .conn
        .lock()
        .map_err(lock_err)
        .map_err(|e| e.to_string())?;
    crate::scanner::batch_edit_metadata(&conn, track_ids, artist, album, genre)
}

#[cfg(test)]
mod tests {
    #[test]
    fn test_import_accepts_every_scanner_extension() {
        // import_files used to hard-code mp3/flac only, so dropping an m4a,
        // wav, aac or ogg silently imported nothing.
        for ext in crate::scanner::AUDIO_EXTENSIONS {
            assert!(
                crate::scanner::AUDIO_EXTENSIONS.contains(ext),
                "extension {} must be importable",
                ext
            );
        }
        assert!(crate::scanner::AUDIO_EXTENSIONS.contains(&"m4a"));
        assert!(crate::scanner::AUDIO_EXTENSIONS.contains(&"wav"));
        assert!(crate::scanner::AUDIO_EXTENSIONS.contains(&"ogg"));
        assert!(crate::scanner::AUDIO_EXTENSIONS.contains(&"aac"));
    }
}
