//! Siri Shortcut installation command.

use tauri::Manager;

/// Install the pre-built "Omni Music" Siri Shortcut.
///
/// The signed `.shortcut` file is bundled as a resource in the app bundle.
/// This command copies it to a temporary location and opens it with macOS,
/// which triggers the native Shortcuts import dialog.
#[tauri::command]
pub fn install_siri_shortcut(app: tauri::AppHandle) -> Result<String, String> {
    // Shortcuts.app exists only on macOS; on other platforms this must fail
    // with a clear message instead of trying to run `open`.
    if !cfg!(target_os = "macos") {
        return Err("Siri Shortcuts chỉ khả dụng trên macOS.".to_string());
    }
    let resource_path = app
        .path()
        .resource_dir()
        .map_err(|e| format!("Cannot find resource dir: {}", e))?
        .join("scripts/omni_music.shortcut");

    if !resource_path.exists() {
        return Err(format!(
            "Shortcut file not found at: {}",
            resource_path.display()
        ));
    }

    // Copy to a temp location so macOS can open it
    let tmp_path = std::env::temp_dir().join("omni_music_siri.shortcut");
    std::fs::copy(&resource_path, &tmp_path)
        .map_err(|e| format!("Failed to copy shortcut to temp: {}", e))?;

    // Open the shortcut file — macOS will show the import dialog
    std::process::Command::new("open")
        .arg(&tmp_path)
        .spawn()
        .map_err(|e| format!("Failed to open shortcut: {}", e))?;

    Ok("Shortcut import dialog opened".to_string())
}
