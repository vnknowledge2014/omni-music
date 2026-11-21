//! Window management and OS media controls commands.

use std::sync::Mutex;
use tauri::Manager;

use crate::media_controls;

pub const MAIN_WINDOW_DEFAULT_WIDTH: f64 = 1000.0;
pub const MAIN_WINDOW_DEFAULT_HEIGHT: f64 = 700.0;
/// Minimum main window dimensions aligned with the W3C WCAG 2.1 Reflow /
/// classic smallest smartphone CSS viewport standard (`320 × 480`).
pub const MAIN_WINDOW_MIN_WIDTH: f64 = 320.0;
pub const MAIN_WINDOW_MIN_HEIGHT: f64 = 480.0;
pub const MINI_PLAYER_DEFAULT_SIZE: f64 = 300.0;
pub const MINI_PLAYER_MIN_SIZE: f64 = 200.0;

static PRE_MINI_MAIN_WINDOW_SIZE: Mutex<Option<(f64, f64)>> = Mutex::new(None);

fn clamp_main_window_size(width: f64, height: f64) -> tauri::LogicalSize<f64> {
    let safe_w = if width.is_finite() {
        width.max(MAIN_WINDOW_MIN_WIDTH)
    } else {
        MAIN_WINDOW_DEFAULT_WIDTH
    };
    let safe_h = if height.is_finite() {
        height.max(MAIN_WINDOW_MIN_HEIGHT)
    } else {
        MAIN_WINDOW_DEFAULT_HEIGHT
    };
    tauri::LogicalSize {
        width: safe_w,
        height: safe_h,
    }
}

pub(crate) fn set_mini_player_on_app(app: &tauri::AppHandle, mini: bool) -> Result<(), String> {
    let webview = app
        .get_webview_window("main")
        .ok_or_else(|| "Main window not found".to_string())?;
    set_mini_player(webview.as_ref().window().clone(), mini)
}

#[tauri::command]
pub fn set_mini_player(window: tauri::Window, mini: bool) -> Result<(), String> {
    if mini {
        if let (Ok(phys), Ok(scale)) = (window.inner_size(), window.scale_factor()) {
            if scale > 0.0 {
                let logical_w = (phys.width as f64) / scale;
                let logical_h = (phys.height as f64) / scale;
                if logical_w >= MAIN_WINDOW_MIN_WIDTH && logical_h >= MAIN_WINDOW_MIN_HEIGHT {
                    if let Ok(mut guard) = PRE_MINI_MAIN_WINDOW_SIZE.lock() {
                        *guard = Some((logical_w, logical_h));
                    }
                }
            }
        }
        // Allow small size first, then resize
        window
            .set_min_size(Some(tauri::Size::Logical(tauri::LogicalSize {
                width: MINI_PLAYER_MIN_SIZE,
                height: MINI_PLAYER_MIN_SIZE,
            })))
            .map_err(|e| e.to_string())?;
        window.set_decorations(false).map_err(|e| e.to_string())?;
        window.set_always_on_top(true).map_err(|e| e.to_string())?;
        window
            .set_size(tauri::Size::Logical(tauri::LogicalSize {
                width: MINI_PLAYER_DEFAULT_SIZE,
                height: MINI_PLAYER_DEFAULT_SIZE,
            }))
            .map_err(|e| e.to_string())?;
    } else {
        let restore_size = PRE_MINI_MAIN_WINDOW_SIZE
            .lock()
            .ok()
            .and_then(|mut guard| guard.take())
            .map(|(w, h)| clamp_main_window_size(w, h))
            .unwrap_or_else(|| {
                clamp_main_window_size(MAIN_WINDOW_DEFAULT_WIDTH, MAIN_WINDOW_DEFAULT_HEIGHT)
            });

        window.set_decorations(true).map_err(|e| e.to_string())?;
        window.set_always_on_top(false).map_err(|e| e.to_string())?;
        window
            .set_size(tauri::Size::Logical(restore_size))
            .map_err(|e| e.to_string())?;
        // Restore main window min size matching tauri.conf.json (320 x 480)
        window
            .set_min_size(Some(tauri::Size::Logical(tauri::LogicalSize {
                width: MAIN_WINDOW_MIN_WIDTH,
                height: MAIN_WINDOW_MIN_HEIGHT,
            })))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn has_valid_image_magic(path: &std::path::Path) -> bool {
    use std::io::Read;
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut header = [0u8; 12];
    let Ok(n) = file.read(&mut header) else {
        return false;
    };
    if n < 4 {
        return false;
    }
    header.starts_with(b"\x89PNG\r\n\x1a\n")
        || header.starts_with(b"\xFF\xD8\xFF")
        || header.starts_with(b"GIF8")
        || header.starts_with(b"BM")
        || header.starts_with(b"II*\x00")
        || header.starts_with(b"MM\x00*")
        || (n >= 12 && &header[0..4] == b"RIFF" && &header[8..12] == b"WEBP")
}

/// Normalize any frontend cover representation into a safe `file:///...` URL
/// backed by a verified readable local image file for `souvlaki::MediaMetadata`.
///
/// Why this is strict:
/// In `souvlaki 0.8.3` (`src/platform/macos/mod.rs:320-325`), `load_image_from_url`
/// calls `[[NSImage alloc] initWithContentsOfURL:ns_url(url)]` and immediately
/// invokes `msg_send!(image, size)` **without checking `image == nil`**.
/// - Any schemeless string (`""`, `/Users/...`), custom WebView scheme (`omni://`,
///   `asset://`, `data:`, `blob:`), missing/corrupt local file, OR remote
///   `http(s)://` URL that 404s or fails while offline causes `initWithContentsOfURL:`
///   to return `nil`, triggering an unrecoverable Objective-C null-pointer
///   dereference (`non-unwinding panic. aborting`) that crashes the whole app!
/// - Remote `http(s)://` URLs also block synchronously inside `NSImage` while
///   holding the OS media controls mutex.
pub fn normalize_os_cover_url(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }

    let to_verified_file_url = |path: &std::path::Path| -> Option<String> {
        if path.is_absolute() && path.is_file() && has_valid_image_magic(path) {
            reqwest::Url::from_file_path(path).ok().map(|u| u.to_string())
        } else {
            None
        }
    };

    const LOCAL_PREFIXES: &[&str] = &[
        "asset://localhost",
        "https://asset.localhost",
        "http://asset.localhost",
        "omni://localhost",
        "https://omni.localhost",
        "http://omni.localhost",
        "file://localhost",
        "file://",
    ];

    for prefix in LOCAL_PREFIXES {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            let decoded = urlencoding::decode(rest)
                .map(|c| c.into_owned())
                .unwrap_or_else(|_| rest.to_string());
            #[cfg(unix)]
            let candidate = if decoded.starts_with('/') {
                decoded
            } else {
                format!("/{}", decoded)
            };
            #[cfg(not(unix))]
            let candidate = decoded.trim_start_matches('/').to_string();

            return to_verified_file_url(std::path::Path::new(&candidate));
        }
    }

    let as_path = std::path::Path::new(trimmed);
    if as_path.is_absolute() {
        return to_verified_file_url(as_path);
    }

    if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        let parsed = reqwest::Url::parse(trimmed).ok()?;
        if parsed.path() == "/api/file" {
            for (k, v) in parsed.query_pairs() {
                if k == "path" {
                    return to_verified_file_url(std::path::Path::new(v.as_ref()));
                }
            }
        }
        // Deliberately return None for remote http(s) URLs so NSImage never blocks
        // synchronously on network I/O or aborts the process on 404 / offline nil!
        return None;
    }

    None
}

pub(crate) fn update_os_metadata_with_state(
    state: &media_controls::OSControlsState,
    title: &str,
    artist: &str,
    album: &str,
    cover_url: Option<&str>,
) -> Result<(), String> {
    let formatted_cover_url = normalize_os_cover_url(cover_url);

    if let Ok(mut controls_guard) = state.controls.lock() {
        if let Some(controls) = controls_guard.as_mut() {
            let metadata = souvlaki::MediaMetadata {
                title: Some(title),
                artist: Some(artist),
                album: Some(album),
                cover_url: formatted_cover_url.as_deref(),
                ..Default::default()
            };
            let _ = controls.set_metadata(metadata);
        }
    }
    Ok(())
}

#[tauri::command]
pub fn update_os_metadata(
    app: tauri::AppHandle,
    title: String,
    artist: String,
    album: String,
    cover_url: Option<String>,
) -> Result<(), String> {
    let Some(state) = app.try_state::<media_controls::OSControlsState>() else {
        return Ok(());
    };
    update_os_metadata_with_state(&state, &title, &artist, &album, cover_url.as_deref())
}

pub(crate) fn update_os_playback_state_with_state(
    state: &media_controls::OSControlsState,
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

#[tauri::command]
pub fn update_os_playback_state(
    app: tauri::AppHandle,
    playing: bool,
) -> Result<(), String> {
    let Some(state) = app.try_state::<media_controls::OSControlsState>() else {
        return Ok(());
    };
    update_os_playback_state_with_state(&state, playing)
}

#[cfg(test)]
mod tests {
    use super::{
        clamp_main_window_size, normalize_os_cover_url, MAIN_WINDOW_DEFAULT_HEIGHT,
        MAIN_WINDOW_DEFAULT_WIDTH, MAIN_WINDOW_MIN_HEIGHT, MAIN_WINDOW_MIN_WIDTH,
    };

    #[test]
    fn test_tauri_conf_min_window_bounds_sync_with_window_constants() {
        let conf_str = include_str!("../../tauri.conf.json");
        let conf: serde_json::Value =
            serde_json::from_str(conf_str).expect("parse src-tauri/tauri.conf.json");
        let win = &conf["app"]["windows"][0];
        assert_eq!(
            win["width"].as_f64(),
            Some(MAIN_WINDOW_DEFAULT_WIDTH),
            "tauri.conf.json width must match MAIN_WINDOW_DEFAULT_WIDTH"
        );
        assert_eq!(
            win["height"].as_f64(),
            Some(MAIN_WINDOW_DEFAULT_HEIGHT),
            "tauri.conf.json height must match MAIN_WINDOW_DEFAULT_HEIGHT"
        );
        assert_eq!(
            win["minWidth"].as_f64(),
            Some(MAIN_WINDOW_MIN_WIDTH),
            "tauri.conf.json minWidth must match MAIN_WINDOW_MIN_WIDTH (320)"
        );
        assert_eq!(
            win["minHeight"].as_f64(),
            Some(MAIN_WINDOW_MIN_HEIGHT),
            "tauri.conf.json minHeight must match MAIN_WINDOW_MIN_HEIGHT (480)"
        );

        let clamped = clamp_main_window_size(240.0, 300.0);
        assert_eq!(clamped.width, 320.0);
        assert_eq!(clamped.height, 480.0);

        let preserved = clamp_main_window_size(360.0, 620.0);
        assert_eq!(preserved.width, 360.0);
        assert_eq!(preserved.height, 620.0);
    }

    #[test]
    fn test_normalize_os_cover_url_blocks_schemeless_and_custom_scheme_crashes() {
        assert_eq!(normalize_os_cover_url(None), None);
        assert_eq!(normalize_os_cover_url(Some("")), None);
        assert_eq!(normalize_os_cover_url(Some("   ")), None);
        assert_eq!(normalize_os_cover_url(Some("relative/cover.png")), None);
        assert_eq!(
            normalize_os_cover_url(Some("data:image/png;base64,iVBORw0KGgo=")),
            None
        );
        assert_eq!(
            normalize_os_cover_url(Some("blob:http://localhost:5173/abc-123")),
            None
        );
        assert_eq!(
            normalize_os_cover_url(Some("asset://localhost/definitely/missing/cover.png")),
            None
        );
        assert_eq!(
            normalize_os_cover_url(Some("omni://localhost%2Fdefinitely%2Fmissing.png")),
            None
        );

        let mut tmp = tempfile::Builder::new()
            .prefix("omni cover ")
            .suffix(".png")
            .tempfile()
            .expect("create temp cover");
        let p_str = tmp.path().to_str().unwrap().to_string();

        // Empty 0-byte file must be rejected so NSImage never returns nil!
        assert_eq!(normalize_os_cover_url(Some(&p_str)), None);

        // Write valid PNG magic header
        use std::io::Write;
        tmp.write_all(b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR")
            .expect("write PNG header");
        tmp.flush().expect("flush PNG header");

        let from_bare = normalize_os_cover_url(Some(&p_str)).expect("bare existing PNG path");
        assert!(from_bare.starts_with("file:///"), "got {}", from_bare);
        assert!(from_bare.contains("%20"), "spaces must be percent-encoded: {}", from_bare);

        let asset_wrapped = format!("asset://localhost{}", p_str);
        assert_eq!(normalize_os_cover_url(Some(&asset_wrapped)), Some(from_bare.clone()));

        let omni_encoded = format!("omni://localhost{}", urlencoding::encode(&p_str));
        assert_eq!(normalize_os_cover_url(Some(&omni_encoded)), Some(from_bare.clone()));

        let api_file = format!(
            "http://127.0.0.1:37711/api/file?path={}&token=abc",
            urlencoding::encode(&p_str)
        );
        assert_eq!(normalize_os_cover_url(Some(&api_file)), Some(from_bare));

        // Remote HTTP(S) URLs must return None so NSImage never blocks or aborts on 404/offline
        assert_eq!(
            normalize_os_cover_url(Some("https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg")),
            None
        );
    }
}
