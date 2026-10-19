//! Window management and OS media controls commands.

use crate::media_controls;

#[tauri::command]
pub fn set_mini_player(window: tauri::Window, mini: bool) -> Result<(), String> {
    if mini {
        // Allow small size first, then resize
        window
            .set_min_size(Some(tauri::Size::Logical(tauri::LogicalSize {
                width: 200.0,
                height: 200.0,
            })))
            .map_err(|e| e.to_string())?;
        window.set_decorations(false).map_err(|e| e.to_string())?;
        window.set_always_on_top(true).map_err(|e| e.to_string())?;
        window
            .set_size(tauri::Size::Logical(tauri::LogicalSize {
                width: 300.0,
                height: 300.0,
            }))
            .map_err(|e| e.to_string())?;
    } else {
        window.set_decorations(true).map_err(|e| e.to_string())?;
        window.set_always_on_top(false).map_err(|e| e.to_string())?;
        window
            .set_size(tauri::Size::Logical(tauri::LogicalSize {
                width: 1000.0,
                height: 700.0,
            }))
            .map_err(|e| e.to_string())?;
        // Restore min size after resizing back
        window
            .set_min_size(Some(tauri::Size::Logical(tauri::LogicalSize {
                width: 900.0,
                height: 600.0,
            })))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub fn update_os_metadata(
    state: tauri::State<'_, media_controls::OSControlsState>,
    title: String,
    artist: String,
    album: String,
    cover_url: Option<String>,
) -> Result<(), String> {
    let formatted_cover_url = cover_url.map(|c| {
        if c.starts_with("asset://localhost") {
            format!("file://{}", c.trim_start_matches("asset://localhost"))
        } else {
            c
        }
    });

    if let Ok(mut controls_guard) = state.controls.lock() {
        if let Some(controls) = controls_guard.as_mut() {
            let metadata = souvlaki::MediaMetadata {
                title: Some(&title),
                artist: Some(&artist),
                album: Some(&album),
                cover_url: formatted_cover_url.as_deref(),
                ..Default::default()
            };
            let _ = controls.set_metadata(metadata);
        }
    }
    Ok(())
}

#[tauri::command]
pub fn update_os_playback_state(
    state: tauri::State<'_, media_controls::OSControlsState>,
    playing: bool,
) -> Result<(), String> {
    use souvlaki::MediaPlayback;

    if let Ok(mut controls_guard) = state.controls.lock() {
        if let Some(controls) = controls_guard.as_mut() {
            let pb_state = if playing {
                MediaPlayback::Playing { progress: None }
            } else {
                MediaPlayback::Paused { progress: None }
            };
            let _ = controls.set_playback(pb_state);
        }
    }
    Ok(())
}
