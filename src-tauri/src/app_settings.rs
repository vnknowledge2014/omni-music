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

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use gap_core::secret::SecretString;
use gap_route::s1_adapter::DecisionBackend;
use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::gap_gateway::engine::OmniGapEngine;
use crate::gap_gateway::s1_transport::{
    OllamaDecisionModelInfo, OmniS1Backend, OmniS1BackendSpec, SystemOneProviderKind,
    discover_ollama_decision_models, normalize_ollama_base_url, normalize_provider_endpoint,
    probe_http_health,
};

pub const DEFAULT_SYSTEM_ONE_PROVIDER: &str = "auto";
pub const DEFAULT_OLLAMA_SYSTEM_ONE_URL: &str = "http://127.0.0.1:11434";
pub const DEFAULT_OLLAMA_SYSTEM_ONE_MODEL: &str = "laya:322m-multilingual-bf16";
pub const DEFAULT_GEMINI_SYSTEM_ONE_URL: &str = "https://generativelanguage.googleapis.com";
pub const DEFAULT_GEMINI_SYSTEM_ONE_MODEL: &str = "gemini-decision-2";
pub const DEFAULT_LAYA_SERVE_SYSTEM_ONE_URL: &str = "http://127.0.0.1:8000";
pub const DEFAULT_LAYA_SERVE_SYSTEM_ONE_MODEL: &str = "convaiinnovations/laya";
pub const DEFAULT_JEV_LTS_SYSTEM_ONE_URL: &str = "http://127.0.0.1:8000/v1/systemone";
pub const DEFAULT_JEV_LTS_SYSTEM_ONE_MODEL: &str = "jev-1.16.0";
pub const DEFAULT_JEV_SYSTEM_ONE_URL: &str = "http://127.0.0.1:8000/v1/systemone";
pub const DEFAULT_JEV_SYSTEM_ONE_MODEL: &str = "jev-latest";
pub const DEFAULT_LAYA_SYSTEM_ONE_URL: &str = "http://127.0.0.1:8788/v1/systemone";
pub const DEFAULT_SYSTEM_ONE_URL: &str = DEFAULT_LAYA_SYSTEM_ONE_URL;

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
    /// Optional System-1 provider endpoint override (Ollama base URL, Gemini base URL,
    /// Jev/OpenJev `/v1/systemone`, or local Laya daemon URL).
    #[serde(default)]
    pub system_one_url: Option<String>,
    /// Selected System-1 provider mode: `"auto"`, `"ollama"`, `"gemini"`, `"laya_serve"`, `"jev_lts"`, `"jev_custom"`, or `"laya_daemon"`.
    #[serde(default = "default_system_one_provider")]
    pub system_one_provider: String,
    /// Optional explicit System-1 decision model ID (e.g. `"laya:322m-multilingual-bf16"`,
    /// `"gemini-decision-2"`, `"vega"`, `"jev-1.16.0"`, or `"jev-latest"`).
    #[serde(default)]
    pub system_one_model: Option<String>,
    /// Enable the fast System-1 decision engine (`gap-s1`) for routing and UI intent control.
    #[serde(default = "default_use_system_one")]
    pub use_system_one: bool,
    /// Optional fast-tier LLM model (`ollama/...` or `openai/...`) used for concise,
    /// low-risk prompts when opted in by the user.
    #[serde(default)]
    pub fast_agent_model: Option<String>,
    /// Enable opt-in GAP M17 `RUN-108` Pre-Parse `ResponseCache` fast-path for repeated clean
    /// T0 read queries (disabled by default; `OMNI_GAP_RESPONSE_CACHE=1/0` overrides at boot).
    #[serde(default)]
    pub gap_response_cache_enabled: bool,
    /// Enable GAP `LocalIpc` (`unix://` + `GAPB v1` binary framing, owner-only `0o600` socket).
    /// Defaults to `true` on Unix and `false` elsewhere.
    #[serde(default = "default_gap_local_ipc_enabled")]
    pub gap_local_ipc_enabled: bool,
    /// Enable GAP `OfflineLanPqc` (`lan+pqc://` hybrid PQC TLS 1.3 `X25519MLKEM768` + `ML-DSA-65 + Ed25519`).
    /// Opt-in (`false` by default).
    #[serde(default)]
    pub gap_offline_lan_pqc_enabled: bool,
    /// Optional TCP port for `OfflineLanPqc` (defaults to `effective_port() + 1`, e.g. `37712`).
    #[serde(default)]
    pub gap_offline_lan_port: Option<u16>,
    /// Allow café guests to join rooms and browse catalog via guest token.
    #[serde(default = "default_guest_access_enabled")]
    pub guest_access_enabled: bool,
    /// Allow authenticated inbound GAP peer federation (`/ngc/v1`, `/ngc.v1.*`).
    /// Fail-closed (`false`) by default (`FED-002`).
    #[serde(default)]
    pub federation_inbound_enabled: bool,
    /// Allow `yt-dlp` to read browser cookies (`--cookies-from-browser`), which
    /// may trigger macOS Keychain prompts for `Chrome Safe Storage`. Off by default.
    #[serde(default)]
    pub youtube_browser_cookies: bool,
}

fn default_gap_local_ipc_enabled() -> bool {
    cfg!(unix)
}

fn default_guest_access_enabled() -> bool {
    true
}

fn default_system_one_provider() -> String {
    DEFAULT_SYSTEM_ONE_PROVIDER.to_string()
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
            system_one_provider: default_system_one_provider(),
            system_one_model: None,
            use_system_one: false,
            fast_agent_model: None,
            gap_response_cache_enabled: false,
            gap_local_ipc_enabled: default_gap_local_ipc_enabled(),
            gap_offline_lan_pqc_enabled: false,
            gap_offline_lan_port: None,
            guest_access_enabled: true,
            federation_inbound_enabled: false,
            youtube_browser_cookies: false,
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
pub async fn get_system_one_status(
    app: AppHandle,
    probe: Option<bool>,
) -> Result<SystemOneStatus, String> {
    let dir = crate::effective_app_data_dir(&app)?;
    get_system_one_status_in_dir(dir, probe.unwrap_or(false)).await
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SystemOneStatus {
    pub enabled: bool,
    pub reachable: bool,
    pub installed: bool,
    pub url: String,
    pub provider: String,
    pub effective_provider: String,
    pub model: String,
    pub effective_model: String,
    pub has_api_key: bool,
    pub ollama_reachable: bool,
    pub ollama_decision_models: Vec<OllamaDecisionModelInfo>,
    pub laya_daemon_installed: bool,
    pub latency_ms: Option<u64>,
    pub error_detail: Option<String>,
}

/// Optional update payload applied by `set_system_one_enabled` (both IPC & GAP).
#[derive(Clone, Debug, Default)]
pub struct SystemOneConfigUpdate {
    pub enabled: bool,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub system_one_url: Option<String>,
    pub api_key: Option<String>,
    pub clear_api_key: bool,
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn set_system_one_enabled(
    app: AppHandle,
    enabled: bool,
    provider: Option<String>,
    model: Option<String>,
    system_one_url: Option<String>,
    api_key: Option<String>,
    clear_api_key: Option<bool>,
) -> Result<AgentSettings, String> {
    use tauri::Manager as _;
    let dir = crate::effective_app_data_dir(&app)?;
    let gap_engine = app
        .try_state::<Arc<OmniGapEngine>>()
        .map(|s| Arc::clone(&*s));
    update_system_one_config_in_dir(
        dir,
        Some(app),
        gap_engine,
        SystemOneConfigUpdate {
            enabled,
            provider,
            model,
            system_one_url,
            api_key,
            clear_api_key: clear_api_key.unwrap_or(false),
        },
    )
    .await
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

#[allow(dead_code)]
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

const FEDERATION_PEER_TOKEN_FILENAME: &str = "federation_peer_token";

fn generate_federation_peer_token() -> String {
    use rand::RngCore;
    use std::fmt::Write as _;

    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Resolve whether inbound peer federation is enabled, respecting `OMNI_FEDERATION_INBOUND`
/// (`1`/`true` forces enabled; `0`/`false` forces disabled) over `settings.federation_inbound_enabled`.
pub(crate) fn resolve_federation_inbound_enabled(settings: &AgentSettings) -> bool {
    if let Ok(raw) = std::env::var("OMNI_FEDERATION_INBOUND") {
        match raw.trim().to_ascii_lowercase().as_str() {
            "1" | "true" => return true,
            "0" | "false" => return false,
            _ => {}
        }
    }
    settings.federation_inbound_enabled
}

/// Persist `federation_inbound_enabled` in `dir/settings.json` and invalidate the global cache.
pub(crate) fn set_federation_inbound_enabled_in_dir(
    dir: &Path,
    enabled: bool,
) -> Result<AgentSettings, String> {
    let mut current = load_in_dir(dir);
    current.federation_inbound_enabled = enabled;
    save_in_dir(dir, &current)?;
    if let Ok(mut guard) = cache().lock() {
        *guard = None;
    }
    Ok(current)
}

/// Read the dedicated `federation_peer_token` from `dir` if present (strictly `0o600`, non-symlink).
pub(crate) fn load_federation_peer_token_if_present_in_dir(dir: &Path) -> Option<String> {
    let path = dir.join(FEDERATION_PEER_TOKEN_FILENAME);
    match std::fs::symlink_metadata(&path) {
        Ok(_) => crate::secret_io::read_secret_file_string_strict(&path)
            .ok()
            .filter(|s| !s.is_empty())
            .inspect(|t| crate::secrets::register_redactor_secret(t)),
        Err(_) => None,
    }
}

/// Load or atomically create the dedicated 32-byte hex `federation_peer_token` (`SEC-040`, `FED-008`).
pub(crate) fn load_or_create_federation_peer_token_in_dir(dir: &Path) -> Result<String, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let path = dir.join(FEDERATION_PEER_TOKEN_FILENAME);

    match std::fs::symlink_metadata(&path) {
        Ok(_) => {
            let t = crate::secret_io::read_secret_file_string_strict(&path)?;
            if !t.is_empty() {
                crate::secrets::register_redactor_secret(&t);
                return Ok(t);
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.to_string()),
    }

    let token = generate_federation_peer_token();
    crate::secret_io::write_secret_file_atomic(&path, token.as_bytes())?;
    crate::secrets::register_redactor_secret(&token);
    Ok(token)
}

/// Atomically rotate the dedicated `federation_peer_token` in `dir` (`SEC-040`, `FED-008`).
pub(crate) fn rotate_federation_peer_token_in_dir(dir: &Path) -> Result<String, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let path = dir.join(FEDERATION_PEER_TOKEN_FILENAME);

    let token = generate_federation_peer_token();
    crate::secret_io::write_secret_file_atomic(&path, token.as_bytes())?;
    crate::secrets::register_redactor_secret(&token);
    Ok(token)
}

/// Resolve whether GAP M17 `RUN-108` ResponseCache should be enabled at startup, respecting
/// `OMNI_GAP_RESPONSE_CACHE` (`1`/`true` or `0`/`false`) over `settings.gap_response_cache_enabled`.
pub(crate) fn resolve_gap_response_cache_enabled(settings: &AgentSettings) -> bool {
    if let Ok(raw) = std::env::var("OMNI_GAP_RESPONSE_CACHE") {
        match raw.trim().to_ascii_lowercase().as_str() {
            "1" | "true" => return true,
            "0" | "false" => return false,
            _ => {}
        }
    }
    settings.gap_response_cache_enabled
}

fn apply_agent_settings_fields(
    current: &mut AgentSettings,
    agent_model: Option<String>,
    api_base_url: Option<String>,
    fast_agent_model: Option<String>,
    gap_response_cache_enabled: Option<bool>,
) {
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
    if let Some(fm) = fast_agent_model {
        let trimmed = fm.trim();
        current.fast_agent_model = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        };
    }
    if let Some(cache_enabled) = gap_response_cache_enabled {
        current.gap_response_cache_enabled = cache_enabled;
    }
}

pub(crate) fn set_agent_settings_in_dir(
    dir: &std::path::Path,
    agent_model: Option<String>,
    api_base_url: Option<String>,
    fast_agent_model: Option<String>,
    gap_response_cache_enabled: Option<bool>,
) -> Result<AgentSettings, String> {
    let mut current = load_in_dir(dir);
    apply_agent_settings_fields(
        &mut current,
        agent_model,
        api_base_url,
        fast_agent_model,
        gap_response_cache_enabled,
    );
    save_in_dir(dir, &current)?;
    Ok(current)
}

pub(crate) fn set_gap_transport_settings_in_dir(
    dir: &std::path::Path,
    app: Option<&AppHandle>,
    gap_local_ipc_enabled: Option<bool>,
    gap_offline_lan_pqc_enabled: Option<bool>,
    gap_offline_lan_port: Option<u16>,
) -> Result<AgentSettings, String> {
    let mut current = load_in_dir(dir);
    if let Some(v) = gap_local_ipc_enabled {
        current.gap_local_ipc_enabled = v;
    }
    if let Some(v) = gap_offline_lan_pqc_enabled {
        current.gap_offline_lan_pqc_enabled = v;
    }
    if let Some(p) = gap_offline_lan_port {
        current.gap_offline_lan_port = Some(p);
    }
    save_in_dir(dir, &current)?;
    if app.is_some() {
        if let Ok(mut guard) = cache().lock() {
            *guard = Some(current.clone());
        }
    }
    Ok(current)
}

pub(crate) fn set_youtube_browser_cookies_in_dir(
    dir: &std::path::Path,
    app: Option<&AppHandle>,
    enabled: bool,
) -> Result<AgentSettings, String> {
    let mut current = load_in_dir(dir);
    current.youtube_browser_cookies = enabled;
    save_in_dir(dir, &current)?;
    if app.is_some() {
        if let Ok(mut guard) = cache().lock() {
            *guard = Some(current.clone());
        }
    }
    Ok(current)
}

#[derive(Clone, Debug)]
pub(crate) struct ResolvedSystemOneConfig {
    pub configured_provider: SystemOneProviderKind,
    pub effective_provider: SystemOneProviderKind,
    pub endpoint: String,
    pub model: String,
    pub api_key: Option<String>,
}

fn non_empty_env(var: &str) -> Option<String> {
    std::env::var(var)
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn is_legacy_default_laya_url(raw: &str) -> bool {
    let norm = raw.trim().trim_end_matches('/').to_ascii_lowercase();
    matches!(
        norm.as_str(),
        "http://127.0.0.1:8788"
            | "http://127.0.0.1:8788/v1/systemone"
            | "http://127.0.0.1:8788/systemone"
            | "http://localhost:8788"
            | "http://localhost:8788/v1/systemone"
            | "http://localhost:8788/systemone"
    )
}

fn configured_ollama_probe_url(settings: &AgentSettings) -> String {
    let configured_provider = non_empty_env("OMNI_SYSTEM_ONE_PROVIDER")
        .map(|s| SystemOneProviderKind::from_str_lossy(&s))
        .unwrap_or_else(|| SystemOneProviderKind::from_str_lossy(&settings.system_one_provider));
    let url_override = non_empty_env("OMNI_SYSTEM_ONE_URL")
        .or_else(|| {
            settings
                .system_one_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        });
    if configured_provider == SystemOneProviderKind::Ollama {
        if let Some(u) = url_override {
            let norm = normalize_ollama_base_url(&u);
            if !norm.is_empty() {
                return norm;
            }
        }
    }
    DEFAULT_OLLAMA_SYSTEM_ONE_URL.to_owned()
}

pub(crate) fn resolve_system_one_config_in_dir(
    dir: &Path,
    settings: &AgentSettings,
    ollama_models: &[OllamaDecisionModelInfo],
    laya_daemon_installed: bool,
) -> ResolvedSystemOneConfig {
    let configured_provider = non_empty_env("OMNI_SYSTEM_ONE_PROVIDER")
        .map(|s| SystemOneProviderKind::from_str_lossy(&s))
        .unwrap_or_else(|| SystemOneProviderKind::from_str_lossy(&settings.system_one_provider));

    let configured_model = non_empty_env("OMNI_SYSTEM_ONE_MODEL").or_else(|| {
        settings
            .system_one_model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    });

    let configured_url = non_empty_env("OMNI_SYSTEM_ONE_URL").or_else(|| {
        settings
            .system_one_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    });

    let ollama_probe_url = configured_ollama_probe_url(settings);
    let first_ollama_model = ollama_models.first().map(|m| m.name.clone());

    let (effective_provider, endpoint, model) = match configured_provider {
        SystemOneProviderKind::Ollama => {
            let ep = normalize_provider_endpoint(
                SystemOneProviderKind::Ollama,
                configured_url
                    .as_deref()
                    .unwrap_or(DEFAULT_OLLAMA_SYSTEM_ONE_URL),
            );
            let mdl = configured_model
                .or(first_ollama_model)
                .unwrap_or_else(|| DEFAULT_OLLAMA_SYSTEM_ONE_MODEL.to_owned());
            (SystemOneProviderKind::Ollama, ep, mdl)
        }
        SystemOneProviderKind::Gemini => {
            let ep = normalize_provider_endpoint(
                SystemOneProviderKind::Gemini,
                configured_url
                    .as_deref()
                    .unwrap_or(DEFAULT_GEMINI_SYSTEM_ONE_URL),
            );
            let mdl = configured_model.unwrap_or_else(|| DEFAULT_GEMINI_SYSTEM_ONE_MODEL.to_owned());
            (SystemOneProviderKind::Gemini, ep, mdl)
        }
        SystemOneProviderKind::LayaServe => {
            let ep = normalize_provider_endpoint(
                SystemOneProviderKind::LayaServe,
                configured_url
                    .as_deref()
                    .unwrap_or(DEFAULT_LAYA_SERVE_SYSTEM_ONE_URL),
            );
            let mdl =
                configured_model.unwrap_or_else(|| DEFAULT_LAYA_SERVE_SYSTEM_ONE_MODEL.to_owned());
            (SystemOneProviderKind::LayaServe, ep, mdl)
        }
        SystemOneProviderKind::JevLts => {
            let ep = normalize_provider_endpoint(
                SystemOneProviderKind::JevLts,
                configured_url
                    .as_deref()
                    .unwrap_or(DEFAULT_JEV_LTS_SYSTEM_ONE_URL),
            );
            let mdl =
                configured_model.unwrap_or_else(|| DEFAULT_JEV_LTS_SYSTEM_ONE_MODEL.to_owned());
            (SystemOneProviderKind::JevLts, ep, mdl)
        }
        SystemOneProviderKind::JevCustom => {
            let ep = normalize_provider_endpoint(
                SystemOneProviderKind::JevCustom,
                configured_url
                    .as_deref()
                    .unwrap_or(DEFAULT_JEV_SYSTEM_ONE_URL),
            );
            let mdl = configured_model.unwrap_or_else(|| DEFAULT_JEV_SYSTEM_ONE_MODEL.to_owned());
            (SystemOneProviderKind::JevCustom, ep, mdl)
        }
        SystemOneProviderKind::LayaDaemon => {
            let ep = crate::system_one::normalize_system_one_url(
                configured_url
                    .as_deref()
                    .unwrap_or(DEFAULT_LAYA_SYSTEM_ONE_URL),
            );
            let mdl = configured_model
                .unwrap_or_else(|| gap_s1::RECEPTON_LAYA_DEFAULT_MODEL.to_owned());
            (SystemOneProviderKind::LayaDaemon, ep, mdl)
        }
        SystemOneProviderKind::Auto => {
            let non_legacy_url = configured_url
                .as_deref()
                .filter(|u| !is_legacy_default_laya_url(u));
            if !ollama_models.is_empty() {
                let mdl = configured_model
                    .filter(|m| m != gap_s1::RECEPTON_LAYA_DEFAULT_MODEL)
                    .or(first_ollama_model)
                    .unwrap_or_else(|| DEFAULT_OLLAMA_SYSTEM_ONE_MODEL.to_owned());
                (
                    SystemOneProviderKind::Ollama,
                    ollama_probe_url.clone(),
                    mdl,
                )
            } else if laya_daemon_installed {
                let ep = crate::system_one::normalize_system_one_url(
                    non_legacy_url.unwrap_or(DEFAULT_LAYA_SYSTEM_ONE_URL),
                );
                let mdl = configured_model
                    .unwrap_or_else(|| gap_s1::RECEPTON_LAYA_DEFAULT_MODEL.to_owned());
                (SystemOneProviderKind::LayaDaemon, ep, mdl)
            } else if let Some(custom_ep) = non_legacy_url {
                let ep = normalize_provider_endpoint(SystemOneProviderKind::JevCustom, custom_ep);
                let mdl = configured_model
                    .unwrap_or_else(|| DEFAULT_JEV_SYSTEM_ONE_MODEL.to_owned());
                (SystemOneProviderKind::JevCustom, ep, mdl)
            } else {
                let mdl = configured_model
                    .or(first_ollama_model)
                    .unwrap_or_else(|| DEFAULT_OLLAMA_SYSTEM_ONE_MODEL.to_owned());
                (
                    SystemOneProviderKind::Ollama,
                    ollama_probe_url.clone(),
                    mdl,
                )
            }
        }
    };

    let api_key = if matches!(
        effective_provider,
        SystemOneProviderKind::Gemini
            | SystemOneProviderKind::LayaServe
            | SystemOneProviderKind::JevLts
            | SystemOneProviderKind::JevCustom
    ) {
        crate::secrets::get_system_one_api_key_in_dir(dir)
    } else {
        None
    };

    ResolvedSystemOneConfig {
        configured_provider,
        effective_provider,
        endpoint,
        model,
        api_key,
    }
}

struct ActiveS1CacheEntry {
    dir: PathBuf,
    backend: Option<Arc<OmniS1Backend>>,
    refreshed_at: Instant,
}

fn active_s1_cache() -> &'static RwLock<Option<ActiveS1CacheEntry>> {
    static CACHE: OnceLock<RwLock<Option<ActiveS1CacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(None))
}

pub(crate) fn invalidate_active_s1_cache() {
    if let Ok(mut guard) = active_s1_cache().write() {
        *guard = None;
    }
}

fn build_s1_backend_from_resolved(
    resolved: &ResolvedSystemOneConfig,
    timeout: Duration,
) -> Option<OmniS1Backend> {
    if resolved.effective_provider == SystemOneProviderKind::Gemini
        && resolved.api_key.as_deref().is_none_or(|k| k.trim().is_empty())
    {
        return None;
    }
    let spec = OmniS1BackendSpec {
        provider: resolved.effective_provider,
        endpoint: resolved.endpoint.clone(),
        model: resolved.model.clone(),
        api_key: resolved
            .api_key
            .as_ref()
            .map(|s| SecretString::new(s.clone())),
        timeout,
    };
    match OmniS1Backend::from_spec(&spec) {
        Ok(be) => Some(be),
        Err(err) => {
            log::warn!(
                "Failed to build System-1 {} backend ({}): {}",
                resolved.effective_provider.as_str(),
                resolved.endpoint,
                crate::secrets::redact_secret_text(err.message())
            );
            None
        }
    }
}

pub(crate) fn build_active_s1_backend_in_dir(dir: &Path) -> Option<OmniS1Backend> {
    let settings = load_in_dir(dir);
    if !settings.use_system_one {
        return None;
    }
    let configured_provider = non_empty_env("OMNI_SYSTEM_ONE_PROVIDER")
        .map(|s| SystemOneProviderKind::from_str_lossy(&s))
        .unwrap_or_else(|| SystemOneProviderKind::from_str_lossy(&settings.system_one_provider));
    let needs_ollama_discovery = configured_provider == SystemOneProviderKind::Auto
        || (configured_provider == SystemOneProviderKind::Ollama
            && settings
                .system_one_model
                .as_deref()
                .is_none_or(|m| m.trim().is_empty()));
    let ollama_models = if needs_ollama_discovery {
        let probe_url = configured_ollama_probe_url(&settings);
        discover_ollama_decision_models(&probe_url, Duration::from_millis(1200)).unwrap_or_default()
    } else {
        Vec::new()
    };
    let laya_installed = if configured_provider == SystemOneProviderKind::Auto && ollama_models.is_empty()
    {
        crate::system_one_daemon::resolve_laya_entry(Some(dir)).is_some()
    } else {
        false
    };
    let resolved =
        resolve_system_one_config_in_dir(dir, &settings, &ollama_models, laya_installed);
    if resolved.effective_provider == SystemOneProviderKind::Ollama && needs_ollama_discovery && ollama_models.is_empty() {
        return None;
    }
    build_s1_backend_from_resolved(&resolved, Duration::from_millis(8000))
}

pub(crate) fn refresh_active_s1_backend_in_dir(
    dir: &Path,
    gap_engine: Option<&Arc<OmniGapEngine>>,
) -> Option<Arc<OmniS1Backend>> {
    let backend = build_active_s1_backend_in_dir(dir).map(Arc::new);
    if let Ok(mut guard) = active_s1_cache().write() {
        *guard = Some(ActiveS1CacheEntry {
            dir: dir.to_path_buf(),
            backend: backend.clone(),
            refreshed_at: Instant::now(),
        });
    }
    if let Some(engine) = gap_engine {
        let trait_obj = backend
            .as_ref()
            .map(|b| Arc::clone(b) as Arc<dyn DecisionBackend>);
        engine.set_s1_backend(trait_obj);
    }
    backend
}

/// Return the currently cached active System-1 backend without performing disk I/O.
pub(crate) fn cached_active_s1_backend() -> Option<Arc<OmniS1Backend>> {
    active_s1_cache()
        .read()
        .ok()
        .and_then(|guard| guard.as_ref().and_then(|entry| entry.backend.clone()))
}

pub(crate) fn get_or_init_active_s1_backend(dir: &Path) -> Option<Arc<OmniS1Backend>> {
    if !load_in_dir(dir).use_system_one {
        return None;
    }
    if let Ok(guard) = active_s1_cache().read() {
        if let Some(entry) = guard.as_ref() {
            if entry.dir == dir
                && (entry.backend.is_some()
                    || entry.refreshed_at.elapsed() < Duration::from_secs(30))
            {
                return entry.backend.clone();
            }
        }
    }
    refresh_active_s1_backend_in_dir(dir, None)
}

pub(crate) async fn get_system_one_status_in_dir(
    dir: std::path::PathBuf,
    probe: bool,
) -> Result<SystemOneStatus, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let settings = load_in_dir(&dir);
        let probe_url = configured_ollama_probe_url(&settings);
        let (ollama_reachable, ollama_decision_models) =
            match discover_ollama_decision_models(&probe_url, Duration::from_millis(800)) {
                Ok(models) => (true, models),
                Err(_) => (false, Vec::new()),
            };
        let laya_daemon_installed = crate::system_one_daemon::resolve_laya_entry(Some(&dir)).is_some();
        let resolved = resolve_system_one_config_in_dir(
            &dir,
            &settings,
            &ollama_decision_models,
            laya_daemon_installed,
        );
        let has_api_key = crate::secrets::has_system_one_api_key_in_dir(&dir);
        let installed = match resolved.effective_provider {
            SystemOneProviderKind::Ollama => !ollama_decision_models.is_empty(),
            SystemOneProviderKind::LayaDaemon => laya_daemon_installed,
            SystemOneProviderKind::Gemini
            | SystemOneProviderKind::LayaServe
            | SystemOneProviderKind::JevLts
            | SystemOneProviderKind::JevCustom => true,
            SystemOneProviderKind::Auto => !ollama_decision_models.is_empty() || laya_daemon_installed,
        };

        let mut latency_ms: Option<u64> = None;
        let mut error_detail: Option<String> = None;
        let reachable = if probe {
            if resolved.effective_provider == SystemOneProviderKind::Gemini && !has_api_key {
                error_detail = Some("missing_api_key".to_owned());
                false
            } else {
                match build_s1_backend_from_resolved(&resolved, Duration::from_millis(8000)) {
                    Some(be) => match be.probe_live(Duration::from_millis(8000)) {
                        Ok(ms) => {
                            latency_ms = Some(ms);
                            true
                        }
                        Err(err) => {
                            error_detail = Some(crate::secrets::redact_secret_text(err.message()));
                            false
                        }
                    },
                    None => {
                        error_detail = Some("invalid_system_one_config".to_owned());
                        false
                    }
                }
            }
        } else if !settings.use_system_one {
            false
        } else {
            match resolved.effective_provider {
                SystemOneProviderKind::Ollama => {
                    if !ollama_reachable {
                        error_detail = Some("ollama_unreachable".to_owned());
                        false
                    } else if ollama_decision_models
                        .iter()
                        .any(|m| m.name == resolved.model)
                    {
                        true
                    } else {
                        error_detail = Some("model_not_pulled".to_owned());
                        false
                    }
                }
                SystemOneProviderKind::LayaDaemon => {
                    let ok = probe_http_health(&resolved.endpoint, Duration::from_millis(600));
                    if !ok {
                        error_detail = Some(if laya_daemon_installed {
                            "laya_daemon_unreachable".to_owned()
                        } else {
                            "laya_not_installed".to_owned()
                        });
                    }
                    ok
                }
                SystemOneProviderKind::Gemini => {
                    if !has_api_key {
                        error_detail = Some("missing_api_key".to_owned());
                        false
                    } else {
                        resolved.endpoint.starts_with("https://")
                            || resolved.endpoint.starts_with("http://127.0.0.1")
                            || resolved.endpoint.starts_with("http://localhost")
                    }
                }
                SystemOneProviderKind::LayaServe
                | SystemOneProviderKind::JevLts
                | SystemOneProviderKind::JevCustom => {
                    probe_http_health(&resolved.endpoint, Duration::from_millis(600))
                }
                SystemOneProviderKind::Auto => false,
            }
        };

        SystemOneStatus {
            enabled: settings.use_system_one,
            reachable,
            installed,
            url: resolved.endpoint,
            provider: resolved.configured_provider.as_str().to_owned(),
            effective_provider: resolved.effective_provider.as_str().to_owned(),
            model: settings.system_one_model.unwrap_or_default(),
            effective_model: resolved.model,
            has_api_key,
            ollama_reachable,
            ollama_decision_models,
            laya_daemon_installed,
            latency_ms,
            error_detail,
        }
    })
    .await
    .map_err(|e| format!("System-1 status check failed: {}", e))
}

pub(crate) async fn update_system_one_config_in_dir(
    dir: std::path::PathBuf,
    app: Option<AppHandle>,
    gap_engine: Option<Arc<OmniGapEngine>>,
    update: SystemOneConfigUpdate,
) -> Result<AgentSettings, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut current = load_in_dir(&dir);
        current.use_system_one = update.enabled;

        if let Some(raw_provider) = update.provider {
            let trimmed = raw_provider.trim();
            if !trimmed.is_empty() {
                if !SystemOneProviderKind::is_known_str(trimmed) {
                    return Err(format!("Unsupported System-1 provider: {trimmed}"));
                }
                let kind = SystemOneProviderKind::from_str_lossy(trimmed);
                current.system_one_provider = kind.as_str().to_owned();
            }
        } else if !SystemOneProviderKind::is_known_str(&current.system_one_provider) {
            current.system_one_provider = DEFAULT_SYSTEM_ONE_PROVIDER.to_owned();
        }

        if let Some(raw_model) = update.model {
            let trimmed = raw_model.trim();
            current.system_one_model = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_owned())
            };
        }

        let effective_selected_kind =
            SystemOneProviderKind::from_str_lossy(&current.system_one_provider);
        if let Some(raw_url) = update.system_one_url {
            let trimmed = raw_url.trim();
            current.system_one_url = if trimmed.is_empty() {
                None
            } else {
                Some(normalize_provider_endpoint(effective_selected_kind, trimmed))
            };
        }

        if update.clear_api_key {
            crate::secrets::clear_system_one_api_key_in_dir(&dir)?;
        } else if let Some(ref key) = update.api_key {
            let trimmed = key.trim();
            if !trimmed.is_empty() {
                crate::secrets::set_system_one_api_key_in_dir(&dir, trimmed)?;
                if let Some(ref eng) = gap_engine {
                    eng.register_secret(trimmed);
                }
            }
        }

        save_in_dir(&dir, &current)?;
        if app.is_some() {
            if let Ok(mut guard) = cache().lock() {
                *guard = Some(current.clone());
            }
        }

        let probe_url = configured_ollama_probe_url(&current);
        let ollama_models = if effective_selected_kind == SystemOneProviderKind::Auto {
            discover_ollama_decision_models(&probe_url, Duration::from_millis(500))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let laya_installed = if let Some(ref app_h) = app {
            crate::system_one_daemon::is_laya_installed_for_app(app_h)
        } else {
            crate::system_one_daemon::resolve_laya_entry(Some(&dir)).is_some()
        };
        let resolved =
            resolve_system_one_config_in_dir(&dir, &current, &ollama_models, laya_installed);

        if let Some(ref app_h) = app {
            if current.use_system_one
                && resolved.effective_provider == SystemOneProviderKind::LayaDaemon
            {
                if let Some(port) =
                    crate::system_one_daemon::managed_local_port_for_url(&resolved.endpoint)
                {
                    let _ = crate::system_one_daemon::ensure_daemon_running(app_h, port);
                } else {
                    crate::system_one_daemon::stop_daemon(app_h);
                }
            } else {
                crate::system_one_daemon::stop_daemon(app_h);
            }
        }

        invalidate_active_s1_cache();
        refresh_active_s1_backend_in_dir(&dir, gap_engine.as_ref());

        Ok(current)
    })
    .await
    .map_err(|e| format!("System-1 config update task failed: {}", e))?
}

#[tauri::command]
pub fn set_agent_settings(
    app: AppHandle,
    agent_model: Option<String>,
    api_base_url: Option<String>,
    fast_agent_model: Option<String>,
    gap_response_cache_enabled: Option<bool>,
) -> Result<AgentSettings, String> {
    let mut current = load(&app);
    apply_agent_settings_fields(
        &mut current,
        agent_model,
        api_base_url,
        fast_agent_model,
        gap_response_cache_enabled,
    );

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
        assert_eq!(d.fast_agent_model, None);
        assert!(
            !d.gap_response_cache_enabled,
            "GAP ResponseCache must be opt-in by default"
        );
        assert!(
            !d.federation_inbound_enabled,
            "Inbound federation must be fail-closed by default"
        );
        assert_eq!(d.system_one_url, None);
        assert_eq!(d.system_one_provider, DEFAULT_SYSTEM_ONE_PROVIDER);
        assert_eq!(d.system_one_model, None);
    }

    #[test]
    fn test_settings_roundtrip_json() {
        let s = AgentSettings {
            agent_model: "openai/gpt-4o".into(),
            api_base_url: "http://127.0.0.1:20128/v1".into(),
            lan_access: true,
            system_one_url: Some("http://127.0.0.1:11434".into()),
            system_one_provider: "ollama".into(),
            system_one_model: Some("laya:322m-multilingual-bf16".into()),
            use_system_one: false,
            fast_agent_model: Some("ollama/gemma4:e4b".into()),
            gap_response_cache_enabled: true,
            gap_local_ipc_enabled: true,
            gap_offline_lan_pqc_enabled: false,
            gap_offline_lan_port: Some(37712),
            guest_access_enabled: false,
            federation_inbound_enabled: true,
            youtube_browser_cookies: false,
        };
        let back: AgentSettings =
            serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.agent_model, "openai/gpt-4o");
        assert_eq!(back.api_base_url, "http://127.0.0.1:20128/v1");
        assert!(back.lan_access);
        assert_eq!(back.system_one_url.as_deref(), Some("http://127.0.0.1:11434"));
        assert_eq!(back.system_one_provider, "ollama");
        assert_eq!(back.system_one_model.as_deref(), Some("laya:322m-multilingual-bf16"));
        assert!(!back.use_system_one);
        assert_eq!(back.fast_agent_model.as_deref(), Some("ollama/gemma4:e4b"));
        assert!(back.gap_response_cache_enabled);
        assert!(!back.guest_access_enabled);
        assert!(back.federation_inbound_enabled);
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
        assert_eq!(parsed.fast_agent_model, None);
        assert!(!parsed.gap_response_cache_enabled);
        assert!(parsed.guest_access_enabled);
        assert!(!parsed.federation_inbound_enabled);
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

    #[test]
    fn test_auto_system_one_resolution_ignores_legacy_8788_and_cloud_llm_url() {
        let tmp = tempfile::TempDir::new().unwrap();
        let legacy_settings = AgentSettings {
            agent_model: "ollama/gemma4:31b-cloud".into(),
            api_base_url: "https://ollama.com".into(),
            lan_access: false,
            system_one_url: Some("http://127.0.0.1:8788/v1/systemone".into()),
            system_one_provider: "auto".into(),
            system_one_model: None,
            use_system_one: true,
            fast_agent_model: None,
            gap_response_cache_enabled: false,
            gap_local_ipc_enabled: default_gap_local_ipc_enabled(),
            gap_offline_lan_pqc_enabled: false,
            gap_offline_lan_port: None,
            guest_access_enabled: true,
            federation_inbound_enabled: false,
            youtube_browser_cookies: false,
        };
        let discovered = vec![OllamaDecisionModelInfo {
            name: "laya:322m-multilingual-bf16".into(),
            family: Some("modern-bert".into()),
            size_bytes: Some(658_415_141),
            capabilities: vec!["decision".into()],
        }];
        let resolved =
            resolve_system_one_config_in_dir(tmp.path(), &legacy_settings, &discovered, false);
        assert_eq!(resolved.effective_provider, SystemOneProviderKind::Ollama);
        assert_eq!(resolved.endpoint, DEFAULT_OLLAMA_SYSTEM_ONE_URL);
        assert_eq!(resolved.model, "laya:322m-multilingual-bf16");

        let gemini_settings = AgentSettings {
            system_one_provider: "gemini".into(),
            system_one_url: None,
            system_one_model: None,
            ..legacy_settings
        };
        crate::secrets::set_system_one_api_key_in_dir(tmp.path(), "gem-key-abc").unwrap();
        let res_gem = resolve_system_one_config_in_dir(tmp.path(), &gemini_settings, &[], false);
        assert_eq!(res_gem.effective_provider, SystemOneProviderKind::Gemini);
        assert_eq!(res_gem.endpoint, DEFAULT_GEMINI_SYSTEM_ONE_URL);
        assert_eq!(res_gem.model, DEFAULT_GEMINI_SYSTEM_ONE_MODEL);
        assert_eq!(res_gem.model, "gemini-decision-2");
        assert_eq!(res_gem.api_key.as_deref(), Some("gem-key-abc"));

        let gem_v1_settings = AgentSettings {
            system_one_provider: "gemini".into(),
            system_one_url: None,
            system_one_model: Some("gemini-decision-1".into()),
            ..res_gem_base_from(&gemini_settings)
        };
        let res_gem_v1 = resolve_system_one_config_in_dir(tmp.path(), &gem_v1_settings, &[], false);
        assert_eq!(res_gem_v1.model, "gemini-decision-1");

        let laya_serve_settings = AgentSettings {
            system_one_provider: "laya_serve".into(),
            system_one_url: None,
            system_one_model: None,
            ..res_gem_base_from(&gemini_settings)
        };
        let res_ls = resolve_system_one_config_in_dir(tmp.path(), &laya_serve_settings, &[], false);
        assert_eq!(res_ls.effective_provider, SystemOneProviderKind::LayaServe);
        assert_eq!(res_ls.endpoint, DEFAULT_LAYA_SERVE_SYSTEM_ONE_URL);
        assert_eq!(res_ls.model, DEFAULT_LAYA_SERVE_SYSTEM_ONE_MODEL);
        assert_eq!(res_ls.api_key.as_deref(), Some("gem-key-abc"));

        let vega_settings = AgentSettings {
            system_one_provider: "vega".into(),
            system_one_url: Some("http://127.0.0.1:8000/v1/systemone".into()),
            system_one_model: Some("vega".into()),
            ..res_gem_base_from(&gemini_settings)
        };
        let res_vega = resolve_system_one_config_in_dir(tmp.path(), &vega_settings, &[], false);
        assert_eq!(res_vega.effective_provider, SystemOneProviderKind::LayaServe);
        assert_eq!(res_vega.endpoint, "http://127.0.0.1:8000");
        assert_eq!(res_vega.model, "vega");

        let jev_lts_settings = AgentSettings {
            system_one_provider: "jev_lts".into(),
            system_one_url: None,
            system_one_model: None,
            ..res_gem_base_from(&gemini_settings)
        };
        let res_jev_lts = resolve_system_one_config_in_dir(tmp.path(), &jev_lts_settings, &[], false);
        assert_eq!(res_jev_lts.effective_provider, SystemOneProviderKind::JevLts);
        assert_eq!(res_jev_lts.endpoint, DEFAULT_JEV_LTS_SYSTEM_ONE_URL);
        assert_eq!(res_jev_lts.model, "jev-1.16.0");
    }

    fn res_gem_base_from(src: &AgentSettings) -> AgentSettings {
        src.clone()
    }

    #[test]
    fn test_federation_settings_and_peer_token_lifecycle() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path();

        // 1. Default & persistence
        let s0 = load_in_dir(dir);
        assert!(!s0.federation_inbound_enabled);
        let s1 = set_federation_inbound_enabled_in_dir(dir, true).unwrap();
        assert!(s1.federation_inbound_enabled);
        assert!(load_in_dir(dir).federation_inbound_enabled);
        let s2 = set_federation_inbound_enabled_in_dir(dir, false).unwrap();
        assert!(!s2.federation_inbound_enabled);

        // 2. Env override resolution
        let mut s = AgentSettings::default();
        std::env::remove_var("OMNI_FEDERATION_INBOUND");
        assert!(!resolve_federation_inbound_enabled(&s));
        std::env::set_var("OMNI_FEDERATION_INBOUND", "1");
        assert!(resolve_federation_inbound_enabled(&s));
        std::env::set_var("OMNI_FEDERATION_INBOUND", "true");
        assert!(resolve_federation_inbound_enabled(&s));
        s.federation_inbound_enabled = true;
        std::env::set_var("OMNI_FEDERATION_INBOUND", "0");
        assert!(!resolve_federation_inbound_enabled(&s));
        std::env::remove_var("OMNI_FEDERATION_INBOUND");
        assert!(resolve_federation_inbound_enabled(&s));

        // 3. Token lifecycle (absent -> create -> load -> rotate)
        assert!(load_federation_peer_token_if_present_in_dir(dir).is_none());
        let tok1 = load_or_create_federation_peer_token_in_dir(dir).unwrap();
        assert_eq!(tok1.len(), 64);
        assert!(tok1.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(
            load_federation_peer_token_if_present_in_dir(dir).as_deref(),
            Some(tok1.as_str())
        );
        assert_eq!(
            load_or_create_federation_peer_token_in_dir(dir).unwrap(),
            tok1
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::symlink_metadata(dir.join(FEDERATION_PEER_TOKEN_FILENAME))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        let tok2 = rotate_federation_peer_token_in_dir(dir).unwrap();
        assert_eq!(tok2.len(), 64);
        assert_ne!(tok1, tok2);
        assert_eq!(
            load_federation_peer_token_if_present_in_dir(dir).as_deref(),
            Some(tok2.as_str())
        );

        // 4. SEC-040: Refuses symlink and 0o644 files
        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt, symlink};
            let wide_dir = dir.join("wide");
            std::fs::create_dir_all(&wide_dir).unwrap();
            let wide_file = wide_dir.join(FEDERATION_PEER_TOKEN_FILENAME);
            std::fs::write(&wide_file, b"too-permissive-token").unwrap();
            std::fs::set_permissions(&wide_file, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(load_or_create_federation_peer_token_in_dir(&wide_dir).is_err());
            assert!(load_federation_peer_token_if_present_in_dir(&wide_dir).is_none());

            let link_dir = dir.join("sym");
            std::fs::create_dir_all(&link_dir).unwrap();
            let link_file = link_dir.join(FEDERATION_PEER_TOKEN_FILENAME);
            symlink(dir.join(FEDERATION_PEER_TOKEN_FILENAME), &link_file).unwrap();
            assert!(load_or_create_federation_peer_token_in_dir(&link_dir).is_err());
            assert!(rotate_federation_peer_token_in_dir(&link_dir).is_err());
            assert!(load_federation_peer_token_if_present_in_dir(&link_dir).is_none());
        }
    }
}
