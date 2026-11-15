use souvlaki::{MediaControlEvent, MediaControls, PlatformConfig};
use std::sync::Mutex;
use tauri::AppHandle;

pub struct OSControlsState {
    pub controls: Mutex<Option<MediaControls>>,
}

impl OSControlsState {
    /// Inert placeholder state used if OS media controls initialization fails at startup.
    pub fn empty() -> Self {
        Self {
            controls: Mutex::new(None),
        }
    }
}

pub fn init(app_handle: AppHandle) -> Result<OSControlsState, String> {
    #[cfg(target_os = "windows")]
    let hwnd = {
        use tauri::Manager;
        app_handle
            .get_webview_window("main")
            .and_then(|w| w.hwnd().ok())
            .map(|h| h.0 as *mut _)
    };

    #[cfg(not(target_os = "windows"))]
    let hwnd = None;

    let config = PlatformConfig {
        dbus_name: "omnimusic",
        display_name: "Omni Music",
        hwnd,
    };

    let mut controls =
        MediaControls::new(config).map_err(|e| format!("Failed to init souvlaki: {:?}", e))?;

    let app_clone = app_handle.clone();
    controls
        .attach(move |event: MediaControlEvent| match event {
            MediaControlEvent::Play => {
                crate::emit_all(&app_clone, "os-media-play", ());
            }
            MediaControlEvent::Pause => {
                crate::emit_all(&app_clone, "os-media-pause", ());
            }
            MediaControlEvent::Toggle => {
                crate::emit_all(&app_clone, "os-media-toggle", ());
            }
            MediaControlEvent::Next => {
                crate::emit_all(&app_clone, "os-media-next", ());
            }
            MediaControlEvent::Previous => {
                crate::emit_all(&app_clone, "os-media-prev", ());
            }
            _ => (),
        })
        .map_err(|e| format!("Failed to attach events: {:?}", e))?;

    Ok(OSControlsState {
        controls: Mutex::new(Some(controls)),
    })
}
