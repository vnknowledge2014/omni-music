//! Shared, non-secret app settings that both hosts must agree on.
//!
//! The LLM model and API base URL used to live in the WebView's
//! `localStorage`, which is per-browser. A browser client therefore never saw
//! the model configured in the desktop app and silently fell back to the
//! built-in default — producing `model 'llama3' not found` against an Ollama
//! server that has no such model.
//!
//! Same reasoning as `secrets.rs`: configuration the backend acts on belongs to
//! the backend. Clients may still override per call by sending a non-empty
//! value; an empty one means "use what's configured".

use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use tauri::AppHandle;

pub const DEFAULT_SYSTEM_ONE_URL: &str = "http://127.0.0.1:8788/v1/systemone";

pub const DEFAULT_MODEL: &str = "ollama/llama3";
pub const DEFAULT_BASE_URL: &str = "http://localhost:11434";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AgentSettings {
    pub agent_model: String,
    pub api_base_url: String,
    /// Serve the HTTP API on every interface instead of loopback only, so
    /// other devices on the LAN can open the web UI.
    ///
    /// `serde(default)` keeps settings files written before this field existed
    /// readable — without it they fail to parse and `load()` falls back to the
    /// built-in defaults, silently discarding the configured model and base URL.
    #[serde(default)]
    pub lan_access: bool,
    /// Optional Jev / Laya `/v1/systemone` endpoint URL (e.g. `http://127.0.0.1:8788/v1/systemone`
    /// or `http://127.0.0.1:8000/v1/systemone`).
    #[serde(default)]
    pub system_one_url: Option<String>,
    /// Run the local `@receptron/laya` System-1 daemon for fast intent routing.
    /// Defaults to true on desktop once the user has configured or installed it,
    /// but stays false if no daemon has ever been reachable.
    #[serde(default = "default_use_system_one")]
    pub use_system_one: bool,
    /// Allow café guests to join rooms and browse catalog via guest token.
    #[serde(default = "default_guest_access_enabled")]
    pub guest_access_enabled: bool,
}

fn default_guest_access_enabled() -> bool {
    true
}

fn default_use_system_one() -> bool {
    // We intentionally start conservative: a missing daemon is normal, and a
    // failing System-1 fast path must not block the LLM fallback. The UI and
    // setup() can flip this to true once health succeeds.
    false
}

impl Default for AgentSettings {
    fn default() -> Self {
        Self {
            agent_model: DEFAULT_MODEL.to_string(),
            api_base_url: DEFAULT_BASE_URL.to_string(),
            // Off by default: this API can spawn yt-dlp and mutate the
            // library, so reaching beyond loopback is the user's decision.
            lan_access: false,
            system_one_url: None,
            use_system_one: false,
            guest_access_enabled: true,
        }
    }
}

fn cache() -> &'static Mutex<Option<AgentSettings>> {
    static CACHE: OnceLock<Mutex<Option<AgentSettings>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

fn settings_path(app: &AppHandle) -> Result<std::path::PathBuf, String> {
    let dir = crate::effective_app_data_dir(app)?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join("settings.json"))
}

/// Read the stored settings, falling back to defaults.
pub fn load(app: &AppHandle) -> AgentSettings {
    if let Ok(guard) = cache().lock() {
        if let Some(s) = guard.as_ref() {
            return s.clone();
        }
    }
    let loaded = settings_path(app)
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|raw| serde_json::from_str::<AgentSettings>(&raw).ok())
        .unwrap_or_default();
    if let Ok(mut guard) = cache().lock() {
        *guard = Some(loaded.clone());
    }
    loaded
}

/// An explicitly supplied value wins; otherwise use the stored configuration.
pub fn resolve_model(app: &AppHandle, supplied: &str) -> String {
    if !supplied.trim().is_empty() {
        return supplied.to_string();
    }
    let m = load(app).agent_model;
    if m.trim().is_empty() {
        DEFAULT_MODEL.to_string()
    } else {
        m
    }
}

pub fn resolve_base_url(app: &AppHandle, supplied: &str) -> String {
    if !supplied.trim().is_empty() {
        return supplied.to_string();
    }
    let u = load(app).api_base_url;
    if u.trim().is_empty() {
        DEFAULT_BASE_URL.to_string()
    } else {
        u
    }
}

/// `Option` variant for commands whose parameter is optional.
pub fn resolve_base_url_opt(app: &AppHandle, supplied: Option<String>) -> String {
    resolve_base_url(app, supplied.as_deref().unwrap_or(""))
}

pub fn resolve_system_one_url(app: &AppHandle, supplied: Option<&str>) -> String {
    if let Some(u) = supplied.map(str::trim).filter(|s| !s.is_empty()) {
        return crate::system_one::normalize_system_one_url(u);
    }
    // Allow runtime override without mutating settings.
    if let Ok(env_url) = std::env::var("OMNI_SYSTEM_ONE_URL") {
        let trimmed = env_url.trim();
        if !trimmed.is_empty() {
            return crate::system_one::normalize_system_one_url(trimmed);
        }
    }
    let u = load(app).system_one_url.unwrap_or_default();
    if u.trim().is_empty() {
        DEFAULT_SYSTEM_ONE_URL.to_string()
    } else {
        crate::system_one::normalize_system_one_url(&u)
    }
}

#[tauri::command]
pub fn get_agent_settings(app: AppHandle) -> AgentSettings {
    load(&app)
}

#[tauri::command]
pub async fn get_system_one_status(app: AppHandle) -> Result<SystemOneStatus, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let settings = load(&app);
        let configured_url = resolve_system_one_url(&app, settings.system_one_url.as_deref());
        let installed = crate::system_one_daemon::is_laya_installed_for_app(&app);
        let healthy = if settings.use_system_one {
            crate::system_one::check_remote_health(&configured_url, 800)
        } else {
            false
        };
        SystemOneStatus {
            enabled: settings.use_system_one,
            reachable: healthy,
            installed,
            url: configured_url,
        }
    })
    .await
    .map_err(|e| format!("System-1 status check failed: {}", e))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SystemOneStatus {
    pub enabled: bool,
    pub reachable: bool,
    pub installed: bool,
    pub url: String,
}

#[tauri::command]
pub async fn set_system_one_enabled(
    app: AppHandle,
    enabled: bool,
    system_one_url: Option<String>,
) -> Result<AgentSettings, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut current = load(&app);
        current.use_system_one = enabled;
        if let Some(url) = system_one_url {
            let trimmed = url.trim();
            if trimmed.is_empty() {
                current.system_one_url = if enabled {
                    Some(DEFAULT_SYSTEM_ONE_URL.to_string())
                } else {
                    None
                };
            } else {
                current.system_one_url = Some(crate::system_one::normalize_system_one_url(trimmed));
            }
        } else if enabled
            && current
                .system_one_url
                .as_deref()
                .unwrap_or("")
                .trim()
                .is_empty()
        {
            current.system_one_url = Some(DEFAULT_SYSTEM_ONE_URL.to_string());
        }

        if enabled {
            let resolved = resolve_system_one_url(&app, current.system_one_url.as_deref());
            if let Some(port) = crate::system_one_daemon::managed_local_port_for_url(&resolved) {
                let _ = crate::system_one_daemon::ensure_daemon_running(&app, port);
            } else {
                crate::system_one_daemon::stop_daemon(&app);
            }
        } else {
            crate::system_one_daemon::stop_daemon(&app);
        }

        let path = settings_path(&app)?;
        let body = serde_json::to_string_pretty(&current).map_err(|e| e.to_string())?;
        std::fs::write(&path, body).map_err(|e| e.to_string())?;
        if let Ok(mut guard) = cache().lock() {
            *guard = Some(current.clone());
        }
        Ok(current)
    })
    .await
    .map_err(|e| format!("System-1 toggle task failed: {}", e))?
}

/// Whether the HTTP API should listen beyond loopback.
///
/// `OMNI_LAN=1` forces it on without touching the settings file — the escape
/// hatch for a headless/CI run where no one can click the toggle.
pub fn lan_access(app: &AppHandle) -> bool {
    if std::env::var("OMNI_LAN").map(|v| v == "1").unwrap_or(false) {
        return true;
    }
    load(app).lan_access
}

/// Persist the LAN toggle.
///
/// Deliberately NOT part of `set_agent_settings`: that command is reachable
/// over HTTP, which would let any token-bearing browser widen the server's
/// own exposure. This one is only callable from the desktop WebView.
#[tauri::command]
pub fn set_lan_access(app: AppHandle, enabled: bool) -> Result<bool, String> {
    let mut current = load(&app);
    current.lan_access = enabled;

    let path = settings_path(&app)?;
    let body = serde_json::to_string_pretty(&current).map_err(|e| e.to_string())?;
    std::fs::write(&path, body).map_err(|e| e.to_string())?;
    if let Ok(mut guard) = cache().lock() {
        *guard = Some(current);
    }
    Ok(enabled)
}

pub fn guest_access_enabled(app: &AppHandle) -> bool {
    load(app).guest_access_enabled
}

#[tauri::command]
pub fn set_guest_access(app: AppHandle, enabled: bool) -> Result<bool, String> {
    let mut current = load(&app);
    current.guest_access_enabled = enabled;

    let path = settings_path(&app)?;
    let body = serde_json::to_string_pretty(&current).map_err(|e| e.to_string())?;
    std::fs::write(&path, body).map_err(|e| e.to_string())?;
    if let Ok(mut guard) = cache().lock() {
        *guard = Some(current);
    }
    Ok(enabled)
}

/// Read stored settings from a concrete app-data directory (without touching global cache).
pub(crate) fn load_in_dir(dir: &std::path::Path) -> AgentSettings {
    let path = dir.join("settings.json");
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<AgentSettings>(&raw).ok())
        .unwrap_or_default()
}

pub(crate) fn save_in_dir(dir: &std::path::Path, settings: &AgentSettings) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let path = dir.join("settings.json");
    let body = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    std::fs::write(&path, body).map_err(|e| e.to_string())
}

pub(crate) fn resolve_model_in_dir(dir: &std::path::Path, supplied: &str) -> String {
    if !supplied.trim().is_empty() {
        return supplied.to_string();
    }
    let m = load_in_dir(dir).agent_model;
    if m.trim().is_empty() {
        DEFAULT_MODEL.to_string()
    } else {
        m
    }
}

pub(crate) fn resolve_base_url_in_dir(dir: &std::path::Path, supplied: &str) -> String {
    if !supplied.trim().is_empty() {
        return supplied.to_string();
    }
    let u = load_in_dir(dir).api_base_url;
    if u.trim().is_empty() {
        DEFAULT_BASE_URL.to_string()
    } else {
        u
    }
}

pub(crate) fn resolve_system_one_url_in_dir(
    dir: &std::path::Path,
    supplied: Option<&str>,
) -> String {
    if let Some(u) = supplied.map(str::trim).filter(|s| !s.is_empty()) {
        return crate::system_one::normalize_system_one_url(u);
    }
    if let Ok(env_url) = std::env::var("OMNI_SYSTEM_ONE_URL") {
        let trimmed = env_url.trim();
        if !trimmed.is_empty() {
            return crate::system_one::normalize_system_one_url(trimmed);
        }
    }
    let u = load_in_dir(dir).system_one_url.unwrap_or_default();
    if u.trim().is_empty() {
        DEFAULT_SYSTEM_ONE_URL.to_string()
    } else {
        crate::system_one::normalize_system_one_url(&u)
    }
}

pub(crate) fn lan_access_in_dir(dir: &std::path::Path) -> bool {
    if std::env::var("OMNI_LAN").map(|v| v == "1").unwrap_or(false) {
        return true;
    }
    load_in_dir(dir).lan_access
}

pub(crate) fn guest_access_enabled_in_dir(dir: &std::path::Path) -> bool {
    load_in_dir(dir).guest_access_enabled
}

pub(crate) fn set_lan_access_in_dir(dir: &std::path::Path, enabled: bool) -> Result<bool, String> {
    let mut current = load_in_dir(dir);
    current.lan_access = enabled;
    save_in_dir(dir, &current)?;
    Ok(enabled)
}

pub(crate) fn set_guest_access_in_dir(
    dir: &std::path::Path,
    enabled: bool,
) -> Result<bool, String> {
    let mut current = load_in_dir(dir);
    current.guest_access_enabled = enabled;
    save_in_dir(dir, &current)?;
    Ok(enabled)
}

pub(crate) fn set_agent_settings_in_dir(
    dir: &std::path::Path,
    agent_model: Option<String>,
    api_base_url: Option<String>,
) -> Result<AgentSettings, String> {
    let mut current = load_in_dir(dir);
    if let Some(m) = agent_model {
        if !m.trim().is_empty() {
            current.agent_model = m.trim().to_string();
        }
    }
    if let Some(u) = api_base_url {
        if !u.trim().is_empty() {
            current.api_base_url = u.trim().trim_end_matches('/').to_string();
        }
    }
    save_in_dir(dir, &current)?;
    Ok(current)
}

pub(crate) async fn get_system_one_status_in_dir(
    dir: std::path::PathBuf,
) -> Result<SystemOneStatus, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let settings = load_in_dir(&dir);
        let configured_url =
            resolve_system_one_url_in_dir(&dir, settings.system_one_url.as_deref());
        let installed = crate::system_one_daemon::resolve_laya_entry(Some(&dir)).is_some();
        let healthy = if settings.use_system_one {
            crate::system_one::check_remote_health(&configured_url, 800)
        } else {
            false
        };
        SystemOneStatus {
            enabled: settings.use_system_one,
            reachable: healthy,
            installed,
            url: configured_url,
        }
    })
    .await
    .map_err(|e| format!("System-1 status check failed: {}", e))
}

pub(crate) async fn set_system_one_enabled_in_dir(
    dir: std::path::PathBuf,
    enabled: bool,
    system_one_url: Option<String>,
) -> Result<AgentSettings, String> {
    let mut current = load_in_dir(&dir);
    current.use_system_one = enabled;
    if let Some(url) = system_one_url {
        let trimmed = url.trim();
        if trimmed.is_empty() {
            current.system_one_url = if enabled {
                Some(DEFAULT_SYSTEM_ONE_URL.to_string())
            } else {
                None
            };
        } else {
            current.system_one_url = Some(crate::system_one::normalize_system_one_url(trimmed));
        }
    } else if enabled
        && current
            .system_one_url
            .as_deref()
            .unwrap_or("")
            .trim()
            .is_empty()
    {
        current.system_one_url = Some(DEFAULT_SYSTEM_ONE_URL.to_string());
    }
    save_in_dir(&dir, &current)?;
    Ok(current)
}

#[tauri::command]
pub fn set_agent_settings(
    app: AppHandle,
    agent_model: Option<String>,
    api_base_url: Option<String>,
) -> Result<AgentSettings, String> {
    let mut current = load(&app);
    if let Some(m) = agent_model {
        if !m.trim().is_empty() {
            current.agent_model = m.trim().to_string();
        }
    }
    if let Some(u) = api_base_url {
        if !u.trim().is_empty() {
            current.api_base_url = u.trim().trim_end_matches('/').to_string();
        }
    }

    let path = settings_path(&app)?;
    let body = serde_json::to_string_pretty(&current).map_err(|e| e.to_string())?;
    std::fs::write(&path, body).map_err(|e| e.to_string())?;
    if let Ok(mut guard) = cache().lock() {
        *guard = Some(current.clone());
    }
    Ok(current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_defaults_are_sane() {
        let d = AgentSettings::default();
        assert_eq!(d.agent_model, DEFAULT_MODEL);
        assert_eq!(d.api_base_url, DEFAULT_BASE_URL);
        assert!(!d.lan_access, "LAN access must be opt-in");
        assert!(
            d.guest_access_enabled,
            "Guest access should be enabled by default"
        );
        assert!(!d.use_system_one, "System-1 must be opt-in by default");
        assert_eq!(d.system_one_url, None);
    }

    #[test]
    fn test_settings_roundtrip_json() {
        let s = AgentSettings {
            agent_model: "openai/gpt-4o".into(),
            api_base_url: "http://127.0.0.1:20128/v1".into(),
            lan_access: true,
            system_one_url: None,
            use_system_one: false,
            guest_access_enabled: false,
        };
        let back: AgentSettings =
            serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.agent_model, "openai/gpt-4o");
        assert_eq!(back.api_base_url, "http://127.0.0.1:20128/v1");
        assert!(back.lan_access);
        assert!(back.system_one_url.is_none());
        assert!(!back.use_system_one);
        assert!(!back.guest_access_enabled);
    }

    /// Settings files written before `lan_access` existed must still parse.
    /// Without `#[serde(default)]` they do not, and the fallback to defaults
    /// silently discards the user's configured model and base URL.
    #[test]
    fn test_settings_without_lan_field_still_parse() {
        let parsed: AgentSettings = serde_json::from_str(
            r#"{"agent_model":"ollama/gemma","api_base_url":"https://example.invalid"}"#,
        )
        .expect("pre-existing settings file must remain readable");
        assert_eq!(parsed.agent_model, "ollama/gemma");
        assert_eq!(parsed.api_base_url, "https://example.invalid");
        assert!(!parsed.lan_access);
        assert!(parsed.guest_access_enabled);
    }

    #[test]
    fn test_malformed_settings_file_falls_back_to_defaults() {
        // A corrupt file must not brick the agent.
        let parsed = serde_json::from_str::<AgentSettings>("{ not json ");
        assert!(parsed.is_err());
        let fallback = parsed.unwrap_or_default();
        assert_eq!(fallback.agent_model, DEFAULT_MODEL);
        assert!(fallback.guest_access_enabled);
    }
}
