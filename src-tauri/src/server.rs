//! Embedded HTTP API so a plain browser can use the same backend the Tauri
//! WebView does.
//!
//! ## Why this exists
//! The desktop app is the only place that can scan the user's disk, spawn
//! `yt-dlp`/Python, and read the OS keychain. A browser cannot do any of that.
//! By exposing the same command surface over HTTP, a browser on any device
//! gets true feature parity — the desktop machine does the native work on its
//! behalf.
//!
//! ## Security posture
//! This server can delete files and spawn processes, so it is locked down:
//!   * binds `127.0.0.1` unless the user opts into LAN access (settings
//!     toggle, or `OMNI_LAN=1`); the choice applies on next launch
//!   * every request needs a bearer token generated on first run
//!   * file reads reuse the same allowlist as the `omni://` protocol handler
//!   * the token file is created 0600
//!   * the toggle is desktop-only, so a browser client cannot widen the
//!     exposure it is already connected through

use std::io::SeekFrom;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

use axum::{
    body::Body,
    extract::{ConnectInfo, Query, State, WebSocketUpgrade},
    http::{header, HeaderMap, Request, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};
use tokio::sync::broadcast;

use crate::connectors::OmniRuntimeHandles;
use crate::gap_gateway::caller_ctx::OmniCallerCtx;
use crate::gap_gateway::engine::OmniGapEngine;
use crate::gap_gateway::http::GapHttpGateway;

/// Static asset callback used by headless test routers when no `AppHandle` is present.
pub type StaticAssetResolverFn =
    Arc<dyn Fn(&str) -> Option<(Vec<u8>, &'static str)> + Send + Sync>;

/// Default loopback port for the HTTP API.
pub const DEFAULT_PORT: u16 = 37711;

#[derive(Clone)]
pub struct ServerState {
    pub app: Option<AppHandle>,
    pub token: String,
    pub guest_token: Arc<std::sync::RwLock<String>>,
    pub chat_limiter: Arc<std::sync::Mutex<crate::pairing::IpRateLimiter>>,
    pub heavy_limiter: Arc<std::sync::Mutex<crate::pairing::IpRateLimiter>>,
    pub auth_fail_limiter: Arc<std::sync::Mutex<crate::pairing::IpRateLimiter>>,
    pub sse_ip_counts: Arc<std::sync::Mutex<std::collections::HashMap<std::net::IpAddr, usize>>>,
    /// Fan-out of backend events to every connected browser.
    pub events: broadcast::Sender<String>,
    /// Ephemeral PAKE pairing sessions for remote CLI agents.
    pub pairing_state: crate::pairing::PairingState,
    /// Shared GAP HTTP gateway (`GraphQL`, `MCP`, `AG-UI`, `A2A`, health/metrics).
    pub gap_http: Arc<GapHttpGateway>,
    /// Runtime handles powering GAP connectors and `events_tx` SSE forwarding.
    pub handles: Arc<OmniRuntimeHandles>,
    /// Optional fallback static asset resolver when running headless in tests.
    pub test_assets: Option<StaticAssetResolverFn>,
}

/// Handle kept in Tauri state so the frontend can report the URL/token.
pub struct ServerHandle {
    pub token: String,
    pub guest_token: Arc<std::sync::RwLock<String>>,
    pub port: u16,
    /// Whether this process actually bound beyond loopback. Reflects the
    /// setting as it was at launch, not the current setting — the listener
    /// cannot be rebound while it is serving.
    pub lan: bool,
    pub events: broadcast::Sender<String>,
}

/// Where to listen for a given LAN setting.
///
/// `0.0.0.0` already covers loopback, so LAN mode needs one listener rather
/// than two — binding both would fail with `EADDRINUSE`.
pub fn effective_port() -> u16 {
    std::env::var("OMNI_PORT")
        .ok()
        .and_then(|s| s.trim().parse::<u16>().ok())
        .filter(|&p| p > 0)
        .unwrap_or(DEFAULT_PORT)
}

fn bind_addr(lan: bool, port: u16) -> SocketAddr {
    let host = if lan { [0, 0, 0, 0] } else { [127, 0, 0, 1] };
    SocketAddr::from((host, port))
}

/// Best-effort primary LAN address of this machine.
///
/// Resolved from the routing table rather than by enumerating interfaces:
/// a machine typically has several (Wi-Fi, Ethernet, VPN, Docker bridges) and
/// only the one carrying default-route traffic is reachable by peers.
fn lan_ip() -> Option<String> {
    use std::net::UdpSocket;
    // Connecting a UDP socket sends nothing; it just asks the kernel which
    // local address it would use to reach that destination.
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    let ip = sock.local_addr().ok()?.ip();
    if ip.is_loopback() {
        None
    } else {
        Some(ip.to_string())
    }
}

/// Read (or create) the bearer token in the app data directory, 0600.
fn load_or_create_token(app: &AppHandle) -> Result<String, String> {
    let dir = crate::effective_app_data_dir(app)?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("server_token");

    if let Ok(existing) = std::fs::read_to_string(&path) {
        let t = existing.trim().to_string();
        if !t.is_empty() {
            return Ok(t);
        }
    }

    let token = uuid::Uuid::new_v4().to_string();
    std::fs::write(&path, &token).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(token)
}

/// Read (or create) the guest token in the app data directory, 0600.
pub fn load_or_create_guest_token(app: &AppHandle) -> Result<String, String> {
    let dir = crate::effective_app_data_dir(app)?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("guest_token");

    if let Ok(existing) = std::fs::read_to_string(&path) {
        let t = existing.trim().to_string();
        if !t.is_empty() {
            return Ok(t);
        }
    }

    let token = uuid::Uuid::new_v4().to_string();
    std::fs::write(&path, &token).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(token)
}

pub(crate) fn rotate_guest_token_in_dir(
    dir: &std::path::Path,
    handle: &ServerHandle,
) -> Result<String, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let path = dir.join("guest_token");

    let new_token = uuid::Uuid::new_v4().to_string();
    std::fs::write(&path, &new_token).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    if let Ok(mut g) = handle.guest_token.write() {
        *g = new_token.clone();
    }
    Ok(new_token)
}

#[tauri::command]
pub fn rotate_guest_token(
    app: AppHandle,
    handle: tauri::State<'_, ServerHandle>,
) -> Result<String, String> {
    let dir = crate::effective_app_data_dir(&app)?;
    rotate_guest_token_in_dir(&dir, &handle)
}

fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({ "error": "missing or invalid bearer token" })),
    )
        .into_response()
}

/// Constant-time-ish comparison; tokens are UUIDs so length is fixed.
fn token_matches(expected: &str, provided: &str) -> bool {
    if expected.len() != provided.len() {
        return false;
    }
    expected
        .bytes()
        .zip(provided.bytes())
        .fold(0u8, |acc, (a, b)| acc | (a ^ b))
        == 0
}

/// Authorize a request and return `(effective_permission_level, is_guest_token, paired_device_id)`.
///
/// The master file token grants full `write` access (`is_guest_token = false`, `paired_device_id = None`).
/// The café `guest_token` grants `read` access (`is_guest_token = true`, `paired_device_id = None`) and is
/// additionally permitted to invoke per-room `room_*` commands (excluding
/// `room_save_as_playlist`), where `room.rs` enforces `member_token` anti-spoofing,
/// room roles (`owner`/`dj`/`listener`), and blocks `is_pinned` mutations.
/// Paired device tokens are capped at their stored level (`read`, `playback`, or
/// `write`, with `is_guest_token = false` and `paired_device_id = Some(dev_id)`).
fn caller_ctx_from_auth(
    permission: &str,
    is_guest_token: bool,
    paired_device_id: Option<&str>,
    client_ip: std::net::IpAddr,
) -> OmniCallerCtx {
    if is_guest_token {
        OmniCallerCtx::guest(client_ip)
    } else if let Some(dev_id) = paired_device_id.filter(|s| !s.trim().is_empty()) {
        OmniCallerCtx::paired(dev_id, permission, client_ip)
    } else if permission == "write" {
        OmniCallerCtx::admin_web(client_ip)
    } else {
        OmniCallerCtx::paired("anonymous", permission, client_ip)
    }
}

fn authorize_detailed(
    state: &ServerState,
    headers: &HeaderMap,
    query_token: Option<&str>,
) -> Option<(String, bool, Option<String>)> {
    let guest_enabled = state
        .app
        .as_ref()
        .map(crate::app_settings::guest_access_enabled)
        .unwrap_or_else(|| crate::app_settings::guest_access_enabled_in_dir(&state.handles.app_data_dir()));
    let check_token = |t: &str| {
        let t = t.trim();
        if token_matches(&state.token, t) {
            return Some(("write".to_string(), false, None));
        }
        if guest_enabled {
            if let Ok(guest_guard) = state.guest_token.read() {
                if token_matches(&guest_guard, t) {
                    return Some(("read".to_string(), true, None));
                }
            }
        }
        crate::pairing::verify_device_token_with_handles(&state.handles, t)
            .map(|(dev_id, perm)| (perm, false, Some(dev_id)))
    };

    if let Some(v) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        if let Some(t) = v.strip_prefix("Bearer ") {
            if let Some(res) = check_token(t) {
                return Some(res);
            }
        }
    }
    // EventSource and <img>/<audio> cannot set headers, so those routes accept
    // the token as a query parameter instead.
    query_token.and_then(check_token)
}

fn check_ip_limiter(
    limiter_lock: &std::sync::Mutex<crate::pairing::IpRateLimiter>,
    last_sweep: &std::sync::OnceLock<std::sync::Mutex<std::time::Instant>>,
    ip: std::net::IpAddr,
) -> Result<(), std::time::Duration> {
    let mut limiter = limiter_lock.lock().unwrap_or_else(|e| e.into_inner());
    let should_sweep = if limiter.len() > 256 {
        true
    } else {
        let sweep_lock =
            last_sweep.get_or_init(|| std::sync::Mutex::new(std::time::Instant::now()));
        let mut last = sweep_lock.lock().unwrap_or_else(|e| e.into_inner());
        if last.elapsed() >= std::time::Duration::from_secs(60) {
            *last = std::time::Instant::now();
            true
        } else {
            false
        }
    };
    if should_sweep {
        limiter.sweep();
    }
    limiter.check_and_record(ip)
}

/// Returns `true` only when the request actually presented a non-empty bearer
/// or query token candidate. Unauthenticated requests carrying no credentials
/// cannot brute-force a secret and must not poison `auth_fail_limiter` on shared
/// loopback/NAT IPs (though an already locked-out IP is still rejected upfront).
fn should_charge_auth_fail_limiter(headers: &HeaderMap, query_token: Option<&str>) -> bool {
    let has_bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|t| !t.trim().is_empty());
    let has_query = query_token.is_some_and(|t| !t.trim().is_empty());
    has_bearer || has_query
}

fn authorize_with_limiter<F>(
    limiter_lock: &std::sync::Mutex<crate::pairing::IpRateLimiter>,
    last_sweep: &std::sync::OnceLock<std::sync::Mutex<std::time::Instant>>,
    client_ip: std::net::IpAddr,
    headers: &HeaderMap,
    query_token: Option<&str>,
    verify: F,
) -> Result<(String, bool, Option<String>), Box<Response>>
where
    F: FnOnce() -> Option<(String, bool, Option<String>)>,
{
    {
        let mut limiter = limiter_lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(retry_after) = limiter.is_rate_limited(client_ip) {
            return Err(Box::new(
                (
                    StatusCode::TOO_MANY_REQUESTS,
                    Json(json!({
                        "error": format!(
                            "429: Too many failed authentication attempts. Try again after {}s",
                            retry_after.as_secs()
                        )
                    })),
                )
                    .into_response(),
            ));
        }
    }
    match verify() {
        Some(auth) => Ok(auth),
        None => {
            if should_charge_auth_fail_limiter(headers, query_token) {
                let _ = check_ip_limiter(limiter_lock, last_sweep, client_ip);
            }
            Err(Box::new(unauthorized()))
        }
    }
}

fn authorize_request(
    state: &ServerState,
    addr: SocketAddr,
    headers: &HeaderMap,
    query_token: Option<&str>,
) -> Result<(String, bool, Option<String>), Box<Response>> {
    static LAST_AUTH_FAIL_SWEEP: std::sync::OnceLock<std::sync::Mutex<std::time::Instant>> =
        std::sync::OnceLock::new();
    let client_ip = extract_client_ip(addr, headers);
    authorize_with_limiter(
        &state.auth_fail_limiter,
        &LAST_AUTH_FAIL_SWEEP,
        client_ip,
        headers,
        query_token,
        || authorize_detailed(state, headers, query_token),
    )
}

/// Room commands accessible to Café Guest QR clients (`guest_token`), gated
/// inside `room.rs` by `member_token`, room role (`owner`/`dj`/`listener`),
/// and `_caller_permission != "write"` guards on `is_pinned`.
pub fn is_guest_room_command(cmd: &str) -> bool {
    cmd.starts_with("room_") && cmd != "room_save_as_playlist"
}

/// Complete HTTP command allowlist for online Café Guest clients (`guest_token`):
/// includes `read` commands, room commands (except `room_save_as_playlist`),
/// `insert_stream_track` (for YouTube stream playback), and `delete_chat_session`
/// (scoped to the guest's own `owner_device_id` inside `db.rs`).
pub fn is_guest_command_allowed(cmd: &str) -> bool {
    is_exposed(cmd)
        && (permission_sufficient("read", required_permission_for_command(cmd))
            || is_guest_room_command(cmd)
            || matches!(cmd, "insert_stream_track" | "delete_chat_session"))
}

/// Whether `have` meets or exceeds `need`.
///
/// Levels: `read` < `playback` < `write`.
pub fn permission_sufficient(have: &str, need: &str) -> bool {
    matches!(
        (have, need),
        ("write", _) | ("playback", "playback") | ("playback", "read") | ("read", "read")
    )
}

/// Minimum permission required for each exposed HTTP command.
pub fn required_permission_for_command(cmd: &str) -> &'static str {
    match cmd {
        // Read-only library and agent queries.
        "get_tracks"
        | "search_tracks"
        | "get_tracks_by_genre"
        | "get_genres"
        | "get_albums"
        | "get_album_tracks"
        | "get_artists"
        | "get_artist_tracks"
        | "get_playlists"
        | "get_playlist_tracks"
        | "get_favorite_tracks"
        | "get_playback_history"
        | "get_daily_mix"
        | "get_focus_space"
        | "get_workout_space"
        | "get_relax_space"
        | "get_similar_track"
        | "get_library_folders"
        | "get_eq_presets"
        | "get_cached_track_eq"
        | "get_agent_memories"
        | "global_search"
        | "get_agent_settings"
        | "get_chat_session"
        | "list_chat_sessions"
        | "get_session_trajectory"
        | "agent_chat"
        | "search_youtube"
        | "youtube_mix"
        | "fetch_lyrics"
        | "analyze_track"
        | "analyze_eq"
        | "room_list"
        | "room_get"
        | "room_join"
        | "room_leave"
        | "get_auth_info"
        | "get_room_share_info"
        | "room_heartbeat"
        | "room_request_add"
        | "room_request_list"
        | "room_request_vote"
        | "room_request_remove"
        | "room_report"
        | "room_playback_ready" => "read",
        // Playback control and anything that directly changes the queue or room state.
        "publish_playback_state"
        | "get_playback_state"
        | "send_remote_command"
        | "insert_stream_track"
        | "audio_stop"
        | "room_play"
        | "room_pause"
        | "room_skip"
        | "room_previous"
        | "room_seek"
        | "room_set_volume"
        | "room_set_repeat"
        | "room_queue_add"
        | "room_queue_add_batch"
        | "room_queue_remove"
        | "room_queue_reorder"
        | "room_queue_clear"
        | "room_queue_add_playlist"
        | "room_transfer_ownership"
        | "room_request_approve"
        | "room_request_reject" => "playback",
        // Everything else mutates the library or settings (including `room_save_as_playlist`).
        _ => "write",
    }
}

#[derive(Deserialize)]
pub struct TokenQuery {
    pub token: Option<String>,
}

/// Health/handshake endpoint — the only route that does not require a token.
async fn health() -> impl IntoResponse {
    Json(json!({ "app": "omni-music", "api": 1 }))
}

// ── Command dispatch ─────────────────────────────────────────────────

/// Commands that are safe to expose. An explicit allowlist, not a catch-all:
/// anything not listed here is unreachable over HTTP even if it is a
/// registered Tauri command.
pub const EXPOSED_COMMANDS: &[&str] = &[
    // read-only library queries
    "get_tracks",
    "search_tracks",
    "get_tracks_by_genre",
    "get_genres",
    "get_albums",
    "get_album_tracks",
    "get_artists",
    "get_artist_tracks",
    "get_playlists",
    "get_playlist_tracks",
    "get_favorite_tracks",
    "get_playback_history",
    "get_daily_mix",
    "get_focus_space",
    "get_workout_space",
    "get_relax_space",
    "get_similar_track",
    "get_library_folders",
    "get_eq_presets",
    "get_cached_track_eq",
    "get_agent_memories",
    "global_search",
    // mutations the web UI legitimately needs
    "create_playlist",
    "update_playlist",
    "delete_playlist",
    "add_track_to_playlist",
    "remove_track_from_playlist",
    "toggle_favorite",
    "increment_play_count",
    "batch_edit_metadata",
    "add_agent_memory",
    "delete_agent_memory",
    "clear_agent_memories",
    "save_eq_preset",
    "delete_eq_preset",
    "cache_track_eq",
    "undo_last_agent_action",
    "save_track_lyrics",
    // native work done on the browser's behalf
    "search_youtube",
    "youtube_mix",
    "download_youtube",
    "fetch_lyrics",
    "insert_stream_track",
    "agent_chat",
    "get_chat_session",
    "list_chat_sessions",
    "delete_chat_session",
    "get_session_trajectory",
    "save_agent_message",
    "analyze_track",
    "analyze_eq",
    // cross-device playback (Spotify-Connect style)
    "get_agent_settings",
    "set_agent_settings",
    "publish_playback_state",
    "get_playback_state",
    "send_remote_command",
    "audio_stop",
    // paired-device management
    "revoke_paired_device_cmd",
    // room commands (Wave R & V2-1)
    "room_create",
    "room_update",
    "room_delete",
    "room_list",
    "room_get",
    "room_join",
    "room_leave",
    "room_kick",
    "room_set_role",
    "room_play",
    "room_playback_ready",
    "room_pause",
    "room_skip",
    "room_previous",
    "room_seek",
    "room_set_volume",
    "room_queue_add",
    "room_queue_remove",
    "room_queue_reorder",
    "room_queue_clear",
    "room_queue_add_playlist",
    "get_auth_info",
    "get_room_share_info",
    "room_heartbeat",
    "room_set_repeat",
    "room_queue_add_batch",
    "room_transfer_ownership",
    "room_save_as_playlist",
    "room_request_add",
    "room_request_list",
    "room_request_vote",
    "room_request_approve",
    "room_request_reject",
    "room_request_remove",
    "room_report",
];

pub fn is_exposed(cmd: &str) -> bool {
    EXPOSED_COMMANDS.contains(&cmd)
}

/// Normalize command arguments (`null` -> `{}`, reject non-objects) and inject
/// trusted server-side identity metadata, unconditionally overwriting any
/// client-supplied underscore fields.
fn normalize_and_inject_command_args(
    args: Value,
    permission: &str,
    is_guest_token: bool,
    client_ip: std::net::IpAddr,
    paired_device_id: Option<&str>,
) -> Result<Value, &'static str> {
    let mut normalized = match args {
        Value::Null => Value::Object(serde_json::Map::new()),
        Value::Object(_) => args,
        _ => return Err("request body must be a JSON object"),
    };
    let obj = normalized
        .as_object_mut()
        .expect("normalized is guaranteed to be a JSON object");

    if permission != "write" {
        // C1 SSRF / API key exfiltration defense: non-write HTTP callers may never
        // override the LLM endpoint or API key resolved from settings/keychain.
        for key in ["apiBaseUrl", "api_base_url"] {
            if let Some(val) = obj.get(key) {
                if !val.is_null() && !matches!(val, Value::String(s) if s.trim().is_empty()) {
                    return Err("403: Custom apiBaseUrl requires write permission");
                }
            }
            obj.remove(key);
        }
        for key in ["apiKey", "api_key"] {
            if let Some(val) = obj.get(key) {
                if !val.is_null() && !matches!(val, Value::String(s) if s.trim().is_empty()) {
                    return Err("403: Custom apiKey requires write permission");
                }
            }
            obj.remove(key);
        }
    }

    if is_guest_token || permission != "write" {
        // C2 identity spoofing defense: reserve "desktop" for authenticated local/write callers.
        for key in ["deviceId", "device_id", "ownerDeviceId", "owner_device_id"] {
            if let Some(val) = obj.get(key) {
                if val
                    .as_str()
                    .is_some_and(|s| s.trim().eq_ignore_ascii_case("desktop"))
                {
                    return Err("403: Reserved deviceId 'desktop' requires write permission");
                }
            }
        }
    }

    obj.insert(
        "_caller_permission".to_string(),
        Value::String(permission.to_string()),
    );
    obj.insert("_is_guest_token".to_string(), Value::Bool(is_guest_token));
    obj.insert(
        "_client_ip".to_string(),
        Value::String(client_ip.to_string()),
    );
    obj.insert(
        "_paired_device_id".to_string(),
        match paired_device_id {
            Some(id) => Value::String(id.to_string()),
            None => Value::Null,
        },
    );
    Ok(normalized)
}

async fn command_handler(
    State(state): State<Arc<ServerState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    axum::extract::Path(cmd): axum::extract::Path<String>,
    headers: HeaderMap,
    Json(args): Json<Value>,
) -> Response {
    let (permission, is_guest_token, paired_device_id) =
        match authorize_request(&state, addr, &headers, None) {
            Ok(res) => res,
            Err(resp) => return *resp,
        };
    if !is_exposed(&cmd) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": format!("command '{}' is not exposed over HTTP", cmd) })),
        )
            .into_response();
    }
    let required = required_permission_for_command(&cmd);
    let guest_allowed = is_guest_token && is_guest_command_allowed(&cmd);
    if !permission_sufficient(&permission, required) && !guest_allowed {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": format!("command '{}' requires '{}' permission, have '{}'", cmd, required, permission)
            })),
        )
            .into_response();
    }

    let client_ip = extract_client_ip(addr, &headers);

    if permission != "write" {
        if cmd == "agent_chat" {
            static LAST_CHAT_LIMITER_SWEEP: std::sync::OnceLock<std::sync::Mutex<std::time::Instant>> =
                std::sync::OnceLock::new();
            if let Err(retry_after) =
                check_ip_limiter(&state.chat_limiter, &LAST_CHAT_LIMITER_SWEEP, client_ip)
            {
                return (
                    StatusCode::TOO_MANY_REQUESTS,
                    Json(json!({
                        "error": format!("429: Chat rate limit exceeded (max 10 requests per minute). Try again after {}s", retry_after.as_secs())
                    })),
                )
                    .into_response();
            }
        } else {
            let is_heavy = matches!(
                cmd.as_str(),
                "search_youtube"
                    | "youtube_mix"
                    | "fetch_lyrics"
                    | "analyze_track"
                    | "analyze_eq"
            ) || (cmd == "global_search"
                && args.get("source").and_then(|v| v.as_str()) != Some("library"));
            if is_heavy {
                static LAST_HEAVY_SWEEP: std::sync::OnceLock<std::sync::Mutex<std::time::Instant>> =
                    std::sync::OnceLock::new();
                if let Err(retry_after) =
                    check_ip_limiter(&state.heavy_limiter, &LAST_HEAVY_SWEEP, client_ip)
                {
                    return (
                        StatusCode::TOO_MANY_REQUESTS,
                        Json(json!({
                            "error": format!("429: Rate limit exceeded for heavy operation '{}'. Try again after {}s", cmd, retry_after.as_secs())
                        })),
                    )
                        .into_response();
                }
            }
        }
    }

    let args = match normalize_and_inject_command_args(
        args,
        &permission,
        is_guest_token,
        client_ip,
        paired_device_id.as_deref(),
    ) {
        Ok(validated) => validated,
        Err(msg) => {
            let status = if msg.starts_with("403:") {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::BAD_REQUEST
            };
            return (status, Json(json!({ "error": msg }))).into_response();
        }
    };

    let caller = caller_ctx_from_auth(
        &permission,
        is_guest_token,
        paired_device_id.as_deref(),
        client_ip,
    );

    match crate::server_dispatch::dispatch_via_gap(&state.gap_http.engine, caller, &cmd, args)
        .await
    {
        Ok(value) => (StatusCode::OK, Json(value)).into_response(),
        Err(e) => {
            if e.starts_with("429") || e.contains("Rate limit") || e.contains("Too many") {
                (StatusCode::TOO_MANY_REQUESTS, Json(json!({ "error": e }))).into_response()
            } else if e.starts_with("403")
                || e.contains("Wrong password")
                || e.contains("Password required")
                || e.contains("requires owner")
                || e.contains("Only room owner or DJ")
                || e.contains("Only owner or DJ")
                || e.contains("Authentication required")
            {
                (StatusCode::FORBIDDEN, Json(json!({ "error": e }))).into_response()
            } else {
                (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response()
            }
        }
    }
}

// ── Server-sent events ───────────────────────────────────────────────

/// Upper bound on simultaneous event streams. Each browser tab holds one open
/// indefinitely; without a cap, reloads and crashed tabs accumulate.
const MAX_EVENT_STREAMS: usize = 256;
/// Upper bound on simultaneous SSE connections per client IP.
const MAX_SSE_PER_IP: usize = 12;

struct SseIpGuard {
    counts: Arc<std::sync::Mutex<std::collections::HashMap<std::net::IpAddr, usize>>>,
    ip: std::net::IpAddr,
}

impl Drop for SseIpGuard {
    fn drop(&mut self) {
        let mut map = self.counts.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(count) = map.get_mut(&self.ip) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                map.remove(&self.ip);
            }
        }
    }
}

struct GuardedSseStream<S> {
    inner: std::pin::Pin<Box<S>>,
    _guard: SseIpGuard,
}

impl<S> tokio_stream::Stream for GuardedSseStream<S>
where
    S: tokio_stream::Stream<Item = Result<Vec<u8>, std::io::Error>>,
{
    type Item = Result<Vec<u8>, std::io::Error>;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        self.inner.as_mut().poll_next(cx)
    }
}

fn try_acquire_sse_ip_slot(
    counts: &Arc<std::sync::Mutex<std::collections::HashMap<std::net::IpAddr, usize>>>,
    ip: std::net::IpAddr,
) -> Option<SseIpGuard> {
    let mut map = counts.lock().unwrap_or_else(|e| e.into_inner());
    let current = map.get(&ip).copied().unwrap_or(0);
    if current >= MAX_SSE_PER_IP {
        return None;
    }
    map.insert(ip, current + 1);
    Some(SseIpGuard {
        counts: Arc::clone(counts),
        ip,
    })
}

async fn events_handler(
    State(state): State<Arc<ServerState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Response {
    if let Err(resp) = authorize_request(&state, addr, &headers, q.token.as_deref()) {
        return *resp;
    }
    if state.events.receiver_count() >= MAX_EVENT_STREAMS {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "too many event streams" })),
        )
            .into_response();
    }
    let client_ip = extract_client_ip(addr, &headers);
    let Some(guard) = try_acquire_sse_ip_slot(&state.sse_ip_counts, client_ip) else {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({ "error": "429: too many concurrent event streams from this IP" })),
        )
            .into_response();
    };

    use futures_util_shim::stream_from_dual_broadcast;
    let rx = state.events.subscribe();
    let rx_gap = state.handles.events_tx.subscribe();
    let stream = GuardedSseStream {
        inner: Box::pin(stream_from_dual_broadcast(rx, rx_gap)),
        _guard: guard,
    };
    let body = axum::body::Body::from_stream(stream);

    Response::builder()
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .header("X-Accel-Buffering", "no")
        .body(body)
        .unwrap()
}

/// Minimal adapter turning a broadcast receiver into an SSE byte stream
/// without pulling in the whole `futures` crate.
mod futures_util_shim {
    use std::time::Duration;
    use tokio::sync::broadcast;
    use tokio_stream::wrappers::errors::BroadcastStreamRecvError;
    use tokio_stream::wrappers::{BroadcastStream, IntervalStream};
    use tokio_stream::{Stream, StreamExt};

    /// SSE comment sent periodically so a dead peer is detected.
    ///
    /// Without it a stream with no events never writes to the socket, so a
    /// closed tab is never noticed and its connection lives forever. Those
    /// leaked connections accumulated until the server stopped answering.
    const KEEPALIVE_SECONDS: u64 = 15;

    pub fn stream_from_dual_broadcast(
        rx: broadcast::Receiver<String>,
        rx_gap: broadcast::Receiver<(String, serde_json::Value)>,
    ) -> impl Stream<Item = Result<Vec<u8>, std::io::Error>> {
        let events = BroadcastStream::new(rx).map(|msg| match msg {
            Ok(payload) => Ok(format!("data: {}\n\n", payload).into_bytes()),
            // Emit an actionable SSE resync event when a slow client lags behind.
            Err(BroadcastStreamRecvError::Lagged(missed)) => Ok(format!(
                "data: {{\"event\":\"sse-lagged\",\"payload\":{{\"missed\":{}}}}}\n\n",
                missed
            )
            .into_bytes()),
        });

        let gap_events = BroadcastStream::new(rx_gap).filter_map(|msg| match msg {
            Ok((ev, payload)) => {
                if crate::is_host_local_event(&ev) {
                    return None;
                }
                let json_str = serde_json::json!({
                    "event": ev,
                    "payload": payload,
                })
                .to_string();
                Some(Ok(format!("data: {}\n\n", json_str).into_bytes()))
            }
            Err(BroadcastStreamRecvError::Lagged(missed)) => Some(Ok(format!(
                "data: {{\"event\":\"sse-lagged\",\"payload\":{{\"missed\":{}}}}}\n\n",
                missed
            )
            .into_bytes())),
        });

        let keepalive = IntervalStream::new(tokio::time::interval(Duration::from_secs(
            KEEPALIVE_SECONDS,
        )))
        .map(|_| Ok(b": ping\n\n".to_vec()));

        events.merge(gap_events).merge(keepalive)
    }
}

// ── File streaming ───────────────────────────────────────────────────

#[derive(Deserialize)]
struct FileQuery {
    path: String,
    token: Option<String>,
}

async fn file_handler(
    State(state): State<Arc<ServerState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    method: axum::http::Method,
    headers: HeaderMap,
    Query(q): Query<FileQuery>,
) -> Response {
    if let Err(resp) = authorize_request(&state, addr, &headers, q.token.as_deref()) {
        return *resp;
    }

    let raw_path = if cfg!(windows) && q.path.starts_with('/') {
        &q.path[1..]
    } else {
        &q.path
    };

    let file_path = match state
        .app
        .as_ref()
        .and_then(|app| crate::omni_resolve_path(app, raw_path))
    {
        Some(p) => p,
        None => return (StatusCode::FORBIDDEN, "Forbidden").into_response(),
    };

    serve_resolved_local_file(&file_path, &method, &headers).await
}

/// Maximum slice returned per media `Range` chunk (`1 MiB`).
///
/// Chromium's `<audio>` pipeline stops reading sockets once ~2 MiB is queued
/// in its demuxer buffer; returning >2 MiB leaves sockets mid-transfer with
/// full `Recv-Q` occupying the 6-connection HTTP/1.1 pool per origin. Capping
/// slices at 1 MiB lets the client drain every chunk to EOF cleanly so the
/// connection returns to the idle pool immediately for API commands.
const MAX_MEDIA_RANGE_SLICE_SIZE: u64 = 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
enum ParsedByteRange {
    Suffix(u64),
    Span { start: u64, end: Option<u64> },
    Invalid,
}

fn parse_single_byte_range(raw: &str) -> Option<ParsedByteRange> {
    let spec = raw.trim().strip_prefix("bytes=")?;
    let first = spec.split(',').next()?.trim();
    let (start_str, end_str) = first.split_once('-')?;
    let (start_str, end_str) = (start_str.trim(), end_str.trim());
    if start_str.is_empty() {
        return match end_str.parse::<u64>() {
            Ok(n) => Some(ParsedByteRange::Suffix(n)),
            Err(_) => Some(ParsedByteRange::Invalid),
        };
    }
    let Ok(start) = start_str.parse::<u64>() else {
        return Some(ParsedByteRange::Invalid);
    };
    if end_str.is_empty() {
        return Some(ParsedByteRange::Span { start, end: None });
    }
    match end_str.parse::<u64>() {
        Ok(end) => Some(ParsedByteRange::Span {
            start,
            end: Some(end),
        }),
        Err(_) => Some(ParsedByteRange::Invalid),
    }
}

/// Cap open-ended (`bytes=0-`) or oversized upstream `Range` requests to
/// `max_bytes` so proxied YouTube streams drain quickly and free HTTP/1.1 slots.
fn cap_upstream_range_header(raw: Option<&str>, max_bytes: u64) -> Option<String> {
    let raw = raw?;
    if max_bytes == 0 {
        return Some(raw.to_string());
    }
    match parse_single_byte_range(raw) {
        Some(ParsedByteRange::Span { start, end: None }) => {
            Some(format!("bytes={}-{}", start, start.saturating_add(max_bytes - 1)))
        }
        Some(ParsedByteRange::Span {
            start,
            end: Some(end),
        }) if end >= start && (end - start + 1) > max_bytes => {
            Some(format!("bytes={}-{}", start, start.saturating_add(max_bytes - 1)))
        }
        _ => Some(raw.to_string()),
    }
}

async fn serve_resolved_local_file(
    file_path: &std::path::Path,
    method: &axum::http::Method,
    headers: &HeaderMap,
) -> Response {
    let ext = file_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();

    let content_type = match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "m4a" | "mp4" => "audio/mp4",
        "aac" => "audio/aac",
        "ogg" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        _ => return (StatusCode::UNSUPPORTED_MEDIA_TYPE, "Unsupported media type").into_response(),
    };

    let mut file = match tokio::fs::File::open(&file_path).await {
        Ok(f) => f,
        Err(_) => return (StatusCode::NOT_FOUND, "Not found").into_response(),
    };

    let metadata = match file.metadata().await {
        Ok(m) => m,
        Err(_) => return (StatusCode::INTERNAL_SERVER_ERROR, "Metadata error").into_response(),
    };
    let total_size = metadata.len();

    if total_size == 0 {
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, content_type)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, "0")
            .body(axum::body::Body::empty())
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }

    let mut is_range = false;
    let mut start = 0u64;
    let mut end = total_size - 1;

    if let Some(range_val) = headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
        match parse_single_byte_range(range_val) {
            Some(ParsedByteRange::Suffix(n)) => {
                if n > 0 && total_size > 0 {
                    start = total_size.saturating_sub(n);
                    end = total_size - 1;
                    is_range = true;
                }
            }
            Some(ParsedByteRange::Span {
                start: s,
                end: maybe_end,
            }) => {
                start = s;
                if let Some(e) = maybe_end {
                    end = e;
                }
                is_range = true;
            }
            Some(ParsedByteRange::Invalid) => {
                return Response::builder()
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::CONTENT_RANGE, format!("bytes */{}", total_size))
                    .body(axum::body::Body::empty())
                    .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
            }
            None => {}
        }
    }

    end = std::cmp::min(end, total_size - 1);
    if start >= total_size || start > end {
        return Response::builder()
            .status(StatusCode::RANGE_NOT_SATISFIABLE)
            .header(header::CONTENT_RANGE, format!("bytes */{}", total_size))
            .body(axum::body::Body::empty())
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }

    if is_range && (end - start + 1) > MAX_MEDIA_RANGE_SLICE_SIZE {
        end = start + MAX_MEDIA_RANGE_SLICE_SIZE - 1;
    }

    let content_length = end - start + 1;
    let body = if method == axum::http::Method::HEAD {
        axum::body::Body::empty()
    } else {
        if file.seek(SeekFrom::Start(start)).await.is_err() {
            return (StatusCode::INTERNAL_SERVER_ERROR, "Seek error").into_response();
        }

        // Stream in 64 KB chunks
        const CHUNK_SIZE: usize = 64 * 1024; // 64 KB
        let limited_reader = file.take(content_length);
        let stream = ReaderStream::with_capacity(limited_reader, CHUNK_SIZE);
        axum::body::Body::from_stream(stream)
    };

    let status = if is_range {
        StatusCode::PARTIAL_CONTENT
    } else {
        StatusCode::OK
    };

    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, content_length.to_string());

    if is_range {
        builder = builder.header(
            header::CONTENT_RANGE,
            format!("bytes {}-{}/{}", start, end, total_size),
        );
    }

    builder
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

// ── YouTube streaming ────────────────────────────────────────────────

#[derive(Deserialize)]
struct StreamQuery {
    /// The JS client sends `videoId`; `video_id` is accepted too so a curl or
    /// script written against the Rust parameter name still works.
    #[serde(rename = "videoId", alias = "video_id")]
    video_id: String,
    token: Option<String>,
}

/// Shared client for relaying media, built once.
///
/// A fresh `Client` per request throws away the connection pool, so every one
/// of the many range requests a single track provokes paid a new TLS handshake.
///
/// It carries a connect timeout but deliberately no overall timeout: relaying a
/// whole track legitimately takes minutes, and a total timeout would cut the
/// listener off mid-song.
fn upstream_client() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(15))
            .read_timeout(std::time::Duration::from_secs(30))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

/// Headers worth carrying back from the upstream so `<audio>` can seek.
const FORWARDED_UPSTREAM_HEADERS: &[header::HeaderName] = &[
    header::CONTENT_TYPE,
    header::CONTENT_LENGTH,
    header::CONTENT_RANGE,
    header::ACCEPT_RANGES,
];

/// Parse `"bytes <start>-<end>/<total>"` into `Some((start, end, total))`.
fn parse_content_range_bounds(raw: &str) -> Option<(u64, u64, u64)> {
    let trimmed = raw.trim();
    if trimmed.len() < 6 || !trimmed[..6].eq_ignore_ascii_case("bytes ") {
        return None;
    }
    let rest = trimmed[6..].trim();
    let (range_part, total_part) = rest.split_once('/')?;
    let total = total_part.trim().parse::<u64>().ok()?;
    let (start_s, end_s) = range_part.split_once('-')?;
    let start = start_s.trim().parse::<u64>().ok()?;
    let end = end_s.trim().parse::<u64>().ok()?;
    if end >= start && total > end {
        Some((start, end, total))
    } else {
        None
    }
}

/// Stream an unranged client `GET /api/stream` as a valid `200 OK` response while
/// pulling `MAX_MEDIA_RANGE_SLICE_SIZE` chunks from upstream (`googlevideo.com`
/// throttles unranged `GET`s to ~32 KB/s, whereas ranged `GET`s run at full CDN speed).
fn relay_unranged_via_ranged_chunks(
    client: reqwest::Client,
    initial_url: String,
    video_id: Option<String>,
    first_res: reqwest::Response,
    total_len: u64,
) -> axum::body::Body {
    use tokio_stream::StreamExt;

    let (tx, rx) = tokio::sync::mpsc::channel::<Result<axum::body::Bytes, std::io::Error>>(4);
    tokio::spawn(async move {
        let mut bytes_sent: u64 = 0;
        let mut first_stream = first_res.bytes_stream();
        while let Some(item) = first_stream.next().await {
            match item {
                Ok(chunk) => {
                    bytes_sent = bytes_sent.saturating_add(chunk.len() as u64);
                    if tx.send(Ok(chunk)).await.is_err() {
                        return;
                    }
                }
                Err(e) => {
                    let _ = tx.send(Err(std::io::Error::other(e.to_string()))).await;
                    return;
                }
            }
        }
        if bytes_sent == 0 && total_len > 0 {
            let _ = tx
                .send(Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "upstream returned empty initial range chunk",
                )))
                .await;
            return;
        }

        let mut current_url = initial_url;
        let mut next_start = bytes_sent;
        while next_start < total_len {
            let chunk_end = std::cmp::min(
                next_start.saturating_add(MAX_MEDIA_RANGE_SLICE_SIZE - 1),
                total_len - 1,
            );
            let range_hdr = format!("bytes={}-{}", next_start, chunk_end);
            let mut chunk_res: Option<reqwest::Response> = None;
            let mut last_err: Option<String> = None;

            for attempt in 0..2 {
                match client
                    .get(&current_url)
                    .header(header::RANGE, &range_hdr)
                    .send()
                    .await
                {
                    Ok(r) if r.status().is_success() => {
                        chunk_res = Some(r);
                        break;
                    }
                    Ok(r) => {
                        last_err = Some(format!("HTTP {}", r.status().as_u16()));
                    }
                    Err(e) => {
                        last_err = Some(e.to_string());
                    }
                }
                if attempt == 0 {
                    if let Some(ref vid) = video_id {
                        crate::streamer::invalidate_stream_url(vid);
                        if let Ok(fresh) = crate::streamer::resolve_stream_url(vid).await {
                            current_url = fresh;
                            continue;
                        }
                    }
                    break;
                }
            }

            let Some(resp) = chunk_res else {
                let _ = tx
                    .send(Err(std::io::Error::other(
                        last_err.unwrap_or_else(|| "upstream range chunk failed".to_string()),
                    )))
                    .await;
                return;
            };
            if resp.status() != reqwest::StatusCode::PARTIAL_CONTENT {
                let _ = tx
                    .send(Err(std::io::Error::other(format!(
                        "unexpected non-206 status {} on ranged continuation",
                        resp.status().as_u16()
                    ))))
                    .await;
                return;
            }

            let mut chunk_bytes: u64 = 0;
            let mut stream = resp.bytes_stream();
            while let Some(item) = stream.next().await {
                match item {
                    Ok(chunk) => {
                        chunk_bytes = chunk_bytes.saturating_add(chunk.len() as u64);
                        if tx.send(Ok(chunk)).await.is_err() {
                            return;
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Err(std::io::Error::other(e.to_string()))).await;
                        return;
                    }
                }
            }
            if chunk_bytes == 0 {
                let _ = tx
                    .send(Err(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        "upstream returned empty range chunk",
                    )))
                    .await;
                return;
            }
            next_start = next_start.saturating_add(chunk_bytes);
        }
    });

    axum::body::Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(rx))
}

/// Proxy a YouTube track's audio so a browser can play it.
///
/// A stream track's `file_path` is the pseudo-path `yt:<video_id>`, not a file,
/// so `/api/file` answered 403 and playback in the browser died with no usable
/// message. Only the desktop side can run yt-dlp, so it resolves the real
/// media URL and relays the bytes on the browser's behalf.
///
/// The bytes are relayed rather than the client being redirected: the URL
/// yt-dlp returns is tied to the session and address that resolved it, so
/// another machine on the LAN following a redirect is refused by Google.
///
/// `Range` is forwarded in both directions — without it the browser cannot
/// seek, and some browsers will not begin playback at all.
async fn stream_handler(
    State(state): State<Arc<ServerState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    method: axum::http::Method,
    headers: HeaderMap,
    Query(q): Query<StreamQuery>,
) -> Response {
    if let Err(resp) = authorize_request(&state, addr, &headers, q.token.as_deref()) {
        return *resp;
    }
    // The id reaches yt-dlp as a CLI argument; reject anything malformed here
    // rather than relying on the resolver alone.
    if !crate::streamer::is_valid_video_id(&q.video_id) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid video id" })),
        )
            .into_response();
    }

    let is_head = method == axum::http::Method::HEAD;
    let client_has_range = headers.contains_key(header::RANGE);
    let upstream_method = if is_head {
        reqwest::Method::HEAD
    } else {
        reqwest::Method::GET
    };

    let mut last_conn_err: Option<String> = None;
    let mut upstream_res: Option<reqwest::Response> = None;
    let mut resolved_url: Option<String> = None;

    // Try up to 2 times: if the first attempt used a cached googlevideo URL whose
    // IP binding or signature was invalidated (e.g. IPv6 privacy address rotation
    // causing a connect timeout or 403 Forbidden), evict the cache entry and resolve fresh.
    for attempt in 0..2 {
        let url = match crate::streamer::resolve_stream_url(&q.video_id).await {
            Ok(u) => u,
            Err(e) => {
                return (
                    StatusCode::BAD_GATEWAY,
                    Json(json!({ "error": format!("Không lấy được luồng phát: {}", e) })),
                )
                    .into_response()
            }
        };

        let mut upstream = upstream_client().request(upstream_method.clone(), &url);
        let forwarded_range = if is_head {
            headers
                .get(header::RANGE)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        } else if !client_has_range {
            Some(format!("bytes=0-{}", MAX_MEDIA_RANGE_SLICE_SIZE - 1))
        } else {
            cap_upstream_range_header(
                headers.get(header::RANGE).and_then(|v| v.to_str().ok()),
                MAX_MEDIA_RANGE_SLICE_SIZE,
            )
        };
        if let Some(range) = forwarded_range {
            upstream = upstream.header(header::RANGE, range);
        }

        match upstream.send().await {
            Ok(r) if r.status().is_success() => {
                resolved_url = Some(url);
                upstream_res = Some(r);
                break;
            }
            Ok(r) if r.status() == reqwest::StatusCode::RANGE_NOT_SATISFIABLE => {
                // Out-of-bounds client Range must NOT invalidate a healthy cached stream URL.
                let mut builder = Response::builder()
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::ACCEPT_RANGES, "bytes");
                if let Some(cr) = r.headers().get(header::CONTENT_RANGE) {
                    builder = builder.header(header::CONTENT_RANGE, cr);
                }
                return builder
                    .body(axum::body::Body::empty())
                    .unwrap_or_else(|_| StatusCode::RANGE_NOT_SATISFIABLE.into_response());
            }
            Ok(r) => {
                crate::streamer::invalidate_stream_url(&q.video_id);
                if attempt == 1 {
                    return (
                        StatusCode::BAD_GATEWAY,
                        Json(json!({
                            "error": format!(
                                "Nguồn phát YouTube từ chối truy cập (HTTP {})",
                                r.status().as_u16()
                            )
                        })),
                    )
                        .into_response();
                }
            }
            Err(e) => {
                crate::streamer::invalidate_stream_url(&q.video_id);
                last_conn_err = Some(e.to_string());
            }
        }
    }

    let res = match upstream_res {
        Some(r) => r,
        None => {
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({
                    "error": format!(
                        "Lỗi kết nối tới nguồn phát: {}",
                        last_conn_err.unwrap_or_else(|| "unknown upstream error".to_string())
                    )
                })),
            )
                .into_response()
        }
    };

    if !is_head && !client_has_range && res.status() == reqwest::StatusCode::PARTIAL_CONTENT {
        if let Some((0, _first_end, total_len)) = res
            .headers()
            .get(header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .and_then(parse_content_range_bounds)
        {
            let content_type = res
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("audio/mp4")
                .to_string();
            let initial_url = resolved_url.unwrap_or_default();
            let body = relay_unranged_via_ranged_chunks(
                upstream_client().clone(),
                initial_url,
                Some(q.video_id.clone()),
                res,
                total_len,
            );
            return Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, content_type)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::CONTENT_LENGTH, total_len.to_string())
                .body(body)
                .unwrap_or_else(|_| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({ "error": "could not build stream response" })),
                    )
                        .into_response()
                });
        }
    }

    let status = StatusCode::from_u16(res.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut builder = Response::builder().status(status);
    let mut has_accept_ranges = false;
    for name in FORWARDED_UPSTREAM_HEADERS {
        if let Some(value) = res.headers().get(name) {
            if *name == header::ACCEPT_RANGES {
                has_accept_ranges = true;
            }
            builder = builder.header(name, value);
        }
    }
    if !has_accept_ranges {
        builder = builder.header(header::ACCEPT_RANGES, "bytes");
    }

    let body = if is_head {
        axum::body::Body::empty()
    } else {
        axum::body::Body::from_stream(res.bytes_stream())
    };

    builder
        .body(body)
        .unwrap_or_else(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "could not build stream response" })),
            )
                .into_response()
        })
}

// ── Agent pairing ──────────────────────────────────────────────────────

/// Start a new pairing session so a remote CLI can authenticate.
///
/// Only the desktop master owner (legacy file token) may create pairing codes.
/// Remote paired devices (even with "write" permission) are strictly forbidden (403).
async fn start_pairing_handler(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Json(req): Json<crate::pairing::StartPairingRequest>,
) -> Response {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim);

    let Some(provided_token) = token else {
        return unauthorized();
    };

    if token_matches(&state.token, provided_token) {
        let resp = crate::pairing::start_pairing(&state.pairing_state, req);
        (StatusCode::OK, Json(resp)).into_response()
    } else if crate::pairing::verify_device_token_with_handles(&state.handles, provided_token)
        .is_some()
    {
        (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "Only the desktop master server_token may start pairing sessions. Paired device tokens are forbidden."
            })),
        )
            .into_response()
    } else {
        unauthorized()
    }
}

fn extract_client_ip(
    peer_addr: SocketAddr,
    _headers: &HeaderMap,
) -> std::net::IpAddr {
    // Unauthenticated proxy headers (X-Forwarded-For, X-Real-IP) cannot be trusted
    // on a direct LAN service without a verified reverse proxy. Always use the TCP peer address.
    peer_addr.ip()
}

/// WebSocket upgrade for PAKE v2 pairing session.
async fn pairing_ws_handler(
    State(state): State<Arc<ServerState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let client_ip = extract_client_ip(addr, &headers);
    if let Err(retry_after) = state.pairing_state.check_rate_limit(client_ip) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, retry_after.as_secs().to_string())],
            Json(json!({
                "error": "Too many pairing attempts from this IP. Please try again later.",
                "retry_after_seconds": retry_after.as_secs()
            })),
        )
            .into_response();
    }

    let Some(app) = state.app.clone() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "Pairing websocket requires desktop host" })),
        )
            .into_response();
    };
    let pairing_state = state.pairing_state.clone();
    ws.on_upgrade(move |socket| {
        crate::pairing::handle_pairing_socket(app, pairing_state, socket)
    })
}

// ── Static UI ────────────────────────────────────────────────────────

/// Check if a request path targets the API namespace.
pub fn is_api_path(path: &str) -> bool {
    path.starts_with("/api/") || path == "/api"
}

/// Serve the SAME frontend bundle Tauri embeds in the binary.
///
/// Using `asset_resolver()` rather than a second copy on disk guarantees the
/// browser and the desktop WebView run byte-identical UI — there is no way for
/// them to drift.
///
/// The HTML/JS itself is not secret and needs no token; every API call it makes
/// does. The token arrives as `?token=...` on first load (same pattern Jupyter
/// uses) and is then kept in localStorage.
async fn static_handler(State(state): State<Arc<ServerState>>, uri: axum::http::Uri) -> Response {
    let raw_path = uri.path();
    if is_api_path(raw_path) {
        return (StatusCode::NOT_FOUND, "Not Found").into_response();
    }

    let mut path = raw_path.to_string();
    if path == "/" || path.is_empty() {
        path = "/index.html".to_string();
    }

    if let Some(ref app) = state.app {
        let resolver = app.asset_resolver();
        let asset = resolver.get(path.clone()).or_else(|| {
            // SPA fallback: unknown non-asset routes render the app shell.
            if path.contains('.') {
                None
            } else {
                resolver.get("/index.html".to_string())
            }
        });

        return match asset {
            Some(a) => Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, a.mime_type)
                .header(header::CACHE_CONTROL, cache_control_for(&path))
                .body(axum::body::Body::from(a.bytes))
                .unwrap(),
            None => (StatusCode::NOT_FOUND, "not found").into_response(),
        };
    }

    if let Some(ref resolver) = state.test_assets {
        let asset = resolver(&path).or_else(|| {
            if path.contains('.') {
                None
            } else {
                resolver("/index.html")
            }
        });
        return match asset {
            Some((bytes, mime)) => Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, mime)
                .header(header::CACHE_CONTROL, cache_control_for(&path))
                .body(axum::body::Body::from(bytes))
                .unwrap(),
            None => (StatusCode::NOT_FOUND, "not found").into_response(),
        };
    }

    (StatusCode::NOT_FOUND, "not found").into_response()
}

// ── GAP HTTP handlers ─────────────────────────────────────────────────

async fn graphql_handler(
    State(state): State<Arc<ServerState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let (permission, is_guest_token, paired_device_id) =
        match authorize_request(&state, addr, &headers, None) {
            Ok(res) => res,
            Err(resp) => return *resp,
        };
    let client_ip = extract_client_ip(addr, &headers);
    let caller = caller_ctx_from_auth(
        &permission,
        is_guest_token,
        paired_device_id.as_deref(),
        client_ip,
    );
    crate::gap_gateway::http::handle_graphql_http(
        Arc::clone(&state.gap_http),
        caller,
        headers,
        body,
        &state.chat_limiter,
        &state.heavy_limiter,
    )
    .await
}

async fn graphql_stream_handler(
    State(state): State<Arc<ServerState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let (permission, is_guest_token, paired_device_id) =
        match authorize_request(&state, addr, &headers, None) {
            Ok(res) => res,
            Err(resp) => return *resp,
        };
    let client_ip = extract_client_ip(addr, &headers);
    let caller = caller_ctx_from_auth(
        &permission,
        is_guest_token,
        paired_device_id.as_deref(),
        client_ip,
    );
    crate::gap_gateway::http::handle_graphql_stream_http(
        Arc::clone(&state.gap_http),
        caller,
        headers,
        body,
        &state.chat_limiter,
        &state.heavy_limiter,
    )
    .await
}

async fn ag_ui_chat_handler(
    State(state): State<Arc<ServerState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let (permission, is_guest_token, paired_device_id) =
        match authorize_request(&state, addr, &headers, None) {
            Ok(res) => res,
            Err(resp) => return *resp,
        };
    let client_ip = extract_client_ip(addr, &headers);
    let caller = caller_ctx_from_auth(
        &permission,
        is_guest_token,
        paired_device_id.as_deref(),
        client_ip,
    );
    crate::gap_gateway::http::handle_ag_ui_chat_http(
        Arc::clone(&state.gap_http),
        caller,
        headers,
        body,
        &state.chat_limiter,
    )
    .await
}

async fn healthz_handler(State(state): State<Arc<ServerState>>) -> Response {
    crate::gap_gateway::http::handle_healthz_http(Arc::clone(&state.gap_http)).await
}

async fn readyz_handler(State(state): State<Arc<ServerState>>) -> Response {
    crate::gap_gateway::http::handle_readyz_http(Arc::clone(&state.gap_http)).await
}

async fn metrics_handler(State(state): State<Arc<ServerState>>) -> Response {
    crate::gap_gateway::http::handle_metrics_http(Arc::clone(&state.gap_http)).await
}

/// Single composite fallback:
/// 1) Mounted GAP `HttpModule` facades (`/mcp`, `/ag-ui`, `/.well-known/agent-card.json`,
///    `/a2a`, `/message:send`, `/message:stream`, `/tasks`), enforcing `authorize_request` (`401`)
///    and executing inside `OMNI_CALLER_CTX`.
/// 2) Explicit `404 Not Found` for unknown `/api/*`, `/graphql*`, `/healthz`, `/readyz`, `/metrics`.
/// 3) Fall through to SPA `static_handler` (`/` and UI routes).
async fn composite_fallback_handler(
    State(state): State<Arc<ServerState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    req: Request<Body>,
) -> Response {
    let path = req.uri().path().to_owned();

    if state.gap_http.matches_module_prefix(&path) {
        let (permission, is_guest_token, paired_device_id) =
            match authorize_request(&state, addr, req.headers(), None) {
                Ok(res) => res,
                Err(resp) => return *resp,
            };
        let client_ip = extract_client_ip(addr, req.headers());
        let caller = caller_ctx_from_auth(
            &permission,
            is_guest_token,
            paired_device_id.as_deref(),
            client_ip,
        );
        return state
            .gap_http
            .handle_module_exchange(
                req,
                caller,
                paired_device_id.as_deref(),
                &state.chat_limiter,
                &state.heavy_limiter,
            )
            .await;
    }

    if is_api_path(&path)
        || path == "/graphql"
        || path.starts_with("/graphql/")
        || matches!(path.as_str(), "/healthz" | "/readyz" | "/metrics")
    {
        return (StatusCode::NOT_FOUND, "Not Found").into_response();
    }

    static_handler(State(state), req.uri().clone()).await
}

/// How long a browser may reuse a static asset without asking again.
///
/// Nothing used to say, and a response with no directive may be reused under
/// the heuristic rules — so a browser kept the old `index.html`, which names
/// the hashed bundles, and went on loading the previous build's JavaScript
/// after an update. Content hashing cannot help when the document pointing at
/// the hashes is itself stale.
///
/// The shell must therefore revalidate every time, while the hashed bundles
/// never need to: a new build gives them a new filename.
fn cache_control_for(path: &str) -> &'static str {
    if path.starts_with("/assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    }
}

// ── Bootstrap ────────────────────────────────────────────────────────

pub fn router(state: Arc<ServerState>) -> Router {
    use tower_http::cors::{Any, CorsLayer};
    Router::new()
        .route("/api/health", get(health))
        .route("/api/command/{cmd}", post(command_handler))
        .route("/api/events", get(events_handler))
        .route("/api/file", get(file_handler))
        .route("/api/stream", get(stream_handler))
        .route("/api/pairing/start", post(start_pairing_handler))
        .route("/api/pairing/ws", get(pairing_ws_handler))
        .route("/graphql", post(graphql_handler))
        .route("/graphql/stream", post(graphql_stream_handler))
        .route("/api/ag-ui/chat", post(ag_ui_chat_handler))
        .route("/healthz", get(healthz_handler))
        .route("/readyz", get(readyz_handler))
        .route("/metrics", get(metrics_handler))
        // Single composite fallback: mounted GAP modules -> 404 API/GAP -> static SPA UI.
        .fallback(composite_fallback_handler)
        // The token is the actual access control; CORS stays permissive so a
        // dev server on another port can talk to the app.
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods(Any)
                .allow_headers(Any)
                .expose_headers(Any),
        )
        .with_state(state)
}

/// Start the API. Binds loopback, or every interface when LAN access is on.
pub fn start(
    app: AppHandle,
    engine: Arc<OmniGapEngine>,
    handles: Arc<OmniRuntimeHandles>,
) -> Result<(), String> {
    let token = load_or_create_token(&app)?;
    let guest_token_raw = load_or_create_guest_token(&app)?;
    let guest_token = Arc::new(std::sync::RwLock::new(guest_token_raw));
    let chat_limiter = Arc::new(std::sync::Mutex::new(crate::pairing::IpRateLimiter::new(
        10,
        std::time::Duration::from_secs(60),
    )));
    let heavy_limiter = Arc::new(std::sync::Mutex::new(crate::pairing::IpRateLimiter::new(
        30,
        std::time::Duration::from_secs(60),
    )));
    let auth_fail_limiter = Arc::new(std::sync::Mutex::new(crate::pairing::IpRateLimiter::new(
        30,
        std::time::Duration::from_secs(60),
    )));
    let sse_ip_counts = Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
    let (events, _) = broadcast::channel::<String>(1024);
    let lan = crate::app_settings::lan_access(&app);
    let port = effective_port();

    app.manage(ServerHandle {
        token: token.clone(),
        guest_token: guest_token.clone(),
        port,
        lan,
        events: events.clone(),
    });

    let pairing_state = crate::pairing::PairingState::new();
    app.manage(pairing_state.clone());

    let detected_lan_ip = if lan { lan_ip() } else { None };
    let gap_http = Arc::new(GapHttpGateway::new(
        engine,
        Arc::clone(&handles),
        port,
        lan,
        detected_lan_ip.as_deref(),
        &[],
    )?);

    let state = Arc::new(ServerState {
        app: Some(app.clone()),
        token,
        guest_token,
        chat_limiter,
        heavy_limiter,
        auth_fail_limiter,
        sse_ip_counts,
        events,
        pairing_state,
        gap_http,
        handles,
        test_assets: None,
    });

    // Run the API on its OWN multi-threaded runtime, on its own OS thread.
    //
    // Sharing Tauri's runtime deadlocked the server: command handlers do
    // synchronous work (SQLite locks, subprocess spawns) that pins a worker
    // thread, and long-lived SSE streams occupy more. Under a handful of
    // browser clients the executor starved and every request hung.
    std::thread::Builder::new()
        .name("omni-http-api".into())
        .spawn(move || {
            let worker_count = std::thread::available_parallelism()
                .map(|n| n.get().clamp(4, 16))
                .unwrap_or(8);
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(worker_count)
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    log::error!("Could not build HTTP API runtime: {}", e);
                    return;
                }
            };
            rt.block_on(async move {
                let addr = bind_addr(lan, port);
                match tokio::net::TcpListener::bind(addr).await {
                    Ok(listener) => {
                        if lan {
                            log::warn!(
                                "Omni HTTP API is reachable from the LAN on http://{}:{} — \
                                 any device with the bearer token can use this library",
                                lan_ip().unwrap_or_else(|| "<this machine>".into()),
                                port
                            );
                        } else {
                            log::info!("Omni HTTP API listening on http://{}", addr);
                        }
                        if let Err(e) = axum::serve(
                            listener,
                            router(state).into_make_service_with_connect_info::<SocketAddr>(),
                        )
                        .await
                        {
                            log::error!("HTTP API stopped: {}", e);
                        }
                    }
                    Err(e) => log::warn!("Could not bind HTTP API on {}: {}", addr, e),
                }
            });
        })
        .map_err(|e| format!("Could not start HTTP API thread: {}", e))?;

    Ok(())
}

/// Broadcast a backend event to every connected browser.
///
/// Tauri's own `emit` only reaches the WebView. `crate::emit_all` calls both so
/// a browser client sees exactly the same event stream as the desktop UI —
/// which is what makes 1:1 parity possible rather than aspirational.
pub fn broadcast_event(app: &AppHandle, event: &str, payload: &impl serde::Serialize) {
    if crate::is_host_local_event(event) {
        return;
    }
    if let Some(handle) = app.try_state::<ServerHandle>() {
        // No subscribers is the normal case (nobody has opened the web UI);
        // send() erroring on an empty channel is expected and ignorable.
        if let Ok(frame) = serde_json::to_string(&json!({
            "event": event,
            "payload": payload,
        })) {
            let _ = handle.events.send(frame);
        }
    }
}

/// Frontend handshake: where to reach the API and with what token.
///
/// `lan` is what this process actually bound; `lanPending` means the user
/// changed the toggle since launch and a restart is needed for it to take
/// effect. Separating the two is what lets the UI say so instead of showing a
/// LAN link that nothing is listening on.
pub(crate) fn get_server_info_svc(
    want_lan: bool,
    guest_enabled: bool,
    handle: &ServerHandle,
) -> Value {
    let guest_tok = handle.guest_token.read().map(|g| g.clone()).unwrap_or_default();
    let ip = if handle.lan { lan_ip() } else { None };

    json!({
        "port": handle.port,
        "token": handle.token,
        "url": format!("http://127.0.0.1:{}", handle.port),
        "lan": handle.lan,
        "lanEnabled": want_lan,
        "lanPending": want_lan != handle.lan,
        "lanIp": ip,
        "guestEnabled": guest_enabled,
        "guestToken": guest_tok,
        "guestLanUrl": ip.as_ref().map(|ip| {
            format!(
                "http://{}:{}/?token={}",
                ip,
                handle.port,
                urlencoding::encode(&guest_tok)
            )
        }),
        "lanUrl": ip.as_ref().map(|ip| {
            format!(
                "http://{}:{}/?token={}",
                ip,
                handle.port,
                urlencoding::encode(&handle.token)
            )
        }),
    })
}

#[tauri::command]
pub fn get_server_info(app: AppHandle, handle: tauri::State<'_, ServerHandle>) -> Value {
    let want_lan = crate::app_settings::lan_access(&app);
    let guest_enabled = crate::app_settings::guest_access_enabled(&app);
    get_server_info_svc(want_lan, guest_enabled, &handle)
}

#[tauri::command]
pub fn get_auth_info(args: Option<Value>) -> Value {
    let permission = args
        .as_ref()
        .and_then(|v| v.get("_caller_permission"))
        .and_then(|v| v.as_str())
        .unwrap_or("write")
        .to_string();
    let is_guest = args
        .as_ref()
        .and_then(|v| v.get("_is_guest_token"))
        .and_then(|v| v.as_bool())
        .unwrap_or_else(|| permission == "read");
    json!({
        "permission": permission,
        "is_guest": is_guest,
    })
}

pub(crate) fn get_room_share_info_svc(guest_enabled: bool, handle: &ServerHandle) -> Value {
    let guest_tok = if guest_enabled {
        handle
            .guest_token
            .read()
            .ok()
            .map(|g| g.clone())
            .filter(|s| !s.is_empty())
    } else {
        None
    };
    let ip = if handle.lan { lan_ip() } else { None };
    let base_url = match ip.as_ref() {
        Some(lan_ip_str) => format!("http://{}:{}", lan_ip_str, handle.port),
        None => format!("http://127.0.0.1:{}", handle.port),
    };

    json!({
        "baseUrl": base_url,
        "port": handle.port,
        "lan": handle.lan,
        "lanIp": ip,
        "guestEnabled": guest_enabled,
        "guestToken": guest_tok,
    })
}

/// Safe room-invite origin and guest-token metadata for building shareable room
/// deep-links from Desktop, Admin Web, Paired Devices, or Café Guests.
///
/// SECURITY: NEVER exposes `handle.token` (the master write token). Exposes
/// `guestToken` ONLY when `guestEnabled` is actively `true`.
#[tauri::command]
pub fn get_room_share_info(app: AppHandle, handle: tauri::State<'_, ServerHandle>) -> Value {
    let guest_enabled = crate::app_settings::guest_access_enabled(&app);
    get_room_share_info_svc(guest_enabled, &handle)
}

pub(crate) fn open_web_ui_for_handle(handle: &ServerHandle) -> Result<String, String> {
    let url = format!(
        "http://127.0.0.1:{}/?token={}",
        handle.port,
        urlencoding::encode(&handle.token)
    );

    #[cfg(target_os = "macos")]
    let opener = "open";
    #[cfg(target_os = "windows")]
    let opener = "explorer";
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    let opener = "xdg-open";

    std::process::Command::new(opener)
        .arg(&url)
        .spawn()
        .map_err(|e| format!("Không mở được trình duyệt: {}", e))?;
    Ok(url)
}

/// Open the web UI in the user's default browser, token included.
///
/// Saves the user from hunting for the token file — the reason a bare visit to
/// the port previously showed an empty library and a bearer-token error.
#[tauri::command]
pub fn open_web_ui(handle: tauri::State<'_, ServerHandle>) -> Result<String, String> {
    open_web_ui_for_handle(&handle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_token_matches_exact() {
        assert!(token_matches("abc-123", "abc-123"));
    }

    #[test]
    fn test_token_rejects_wrong_and_prefix() {
        assert!(!token_matches("abc-123", "abc-124"));
        assert!(!token_matches("abc-123", "abc"));
        assert!(!token_matches("abc-123", "abc-1234"));
        assert!(!token_matches("abc-123", ""));
    }

    #[test]
    fn test_exposed_commands_are_an_allowlist() {
        // Destructive / OS-specific commands must NOT be reachable over HTTP.
        for forbidden in [
            "delete_track",
            "fix_metadata",
            "scan_folder",
            "import_files",
            "install_siri_shortcut",
            "set_api_key",
            "has_api_key",
            "clear_api_key",
            "set_mini_player",
            "remove_library_folder",
            "align_lyrics_with_ai",
        ] {
            assert!(
                !is_exposed(forbidden),
                "'{}' must not be exposed over HTTP",
                forbidden
            );
        }
    }

    #[test]
    fn test_read_only_queries_are_exposed() {
        for allowed in ["get_tracks", "get_playlists", "get_albums", "global_search"] {
            assert!(is_exposed(allowed), "'{}' should be exposed", allowed);
        }
    }

    /// The handler never runs if the query cannot deserialize — axum answers
    /// 400 first. An `alias` equal to the field name is a no-op, so the route
    /// accepted only `video_id` while the JS client sends `videoId`, and every
    /// browser playback attempt died as "missing field `video_id`".
    /// The shell names the hashed bundles, so caching it strands a browser on
    /// the previous build — which is exactly what happened: the player kept
    /// running the old JavaScript after an update had shipped.
    #[test]
    fn test_app_shell_must_revalidate() {
        assert_eq!(cache_control_for("/index.html"), "no-cache");
        assert_eq!(cache_control_for("/"), "no-cache");
        // SPA routes fall back to the shell and must not be cached either.
        assert_eq!(cache_control_for("/search"), "no-cache");
    }

    /// A new build gives these a new filename, so reuse is always safe.
    #[test]
    fn test_hashed_bundles_are_immutable() {
        for p in [
            "/assets/index-B5LyOObH.js",
            "/assets/index-5hI2qI2t.css",
            "/assets/some-font.woff2",
        ] {
            assert!(
                cache_control_for(p).contains("immutable"),
                "{} should be cacheable forever",
                p
            );
        }
    }

    #[test]
    fn test_stream_query_accepts_the_name_the_client_sends() {
        let q: StreamQuery = serde_urlencoded::from_str("videoId=kJQP7kiw5Fk&token=t")
            .expect("camelCase must parse");
        assert_eq!(q.video_id, "kJQP7kiw5Fk");
        assert_eq!(q.token.as_deref(), Some("t"));
    }

    #[test]
    fn test_stream_query_also_accepts_the_rust_name() {
        let q: StreamQuery =
            serde_urlencoded::from_str("video_id=kJQP7kiw5Fk").expect("snake_case must parse");
        assert_eq!(q.video_id, "kJQP7kiw5Fk");
        assert!(q.token.is_none());
    }

    #[test]
    fn test_bind_addr_is_loopback_unless_lan_is_on() {
        let local = bind_addr(false, DEFAULT_PORT);
        assert!(
            local.ip().is_loopback(),
            "default must stay on loopback, got {}",
            local.ip()
        );
        assert_eq!(local.port(), DEFAULT_PORT);
    }

    #[test]
    fn test_bind_addr_covers_every_interface_when_lan_is_on() {
        let lan = bind_addr(true, DEFAULT_PORT);
        assert!(
            lan.ip().is_unspecified(),
            "LAN mode must bind 0.0.0.0 so peers can reach it, got {}",
            lan.ip()
        );
        assert_eq!(lan.port(), DEFAULT_PORT);
    }

    #[test]
    fn test_exposed_list_has_no_duplicates() {
        let mut sorted = EXPOSED_COMMANDS.to_vec();
        sorted.sort_unstable();
        let before = sorted.len();
        sorted.dedup();
        assert_eq!(before, sorted.len(), "EXPOSED_COMMANDS contains duplicates");
    }

    #[test]
    fn test_extract_client_ip_ignores_spoofed_headers() {
        let peer: SocketAddr = "192.168.1.50:12345".parse().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", "1.2.3.4".parse().unwrap());
        headers.insert("x-real-ip", "5.6.7.8".parse().unwrap());
        let ip = extract_client_ip(peer, &headers);
        assert_eq!(ip, peer.ip(), "extract_client_ip must use peer address from ConnectInfo, not spoofed headers");
    }

    #[test]
    fn test_api_routes_do_not_fall_back_to_spa() {
        assert!(is_api_path("/api/pairing/session"));
        assert!(is_api_path("/api/command/something"));
        assert!(is_api_path("/api/pairing/ws"));
        assert!(is_api_path("/api/"));
        assert!(is_api_path("/api"));
        assert!(!is_api_path("/"));
        assert!(!is_api_path("/index.html"));
        assert!(!is_api_path("/search"));
        assert!(!is_api_path("/assets/index.js"));
    }

    #[test]
    fn test_save_track_lyrics_is_exposed_and_requires_write_permission() {
        assert!(is_exposed("save_track_lyrics"));
        assert_eq!(required_permission_for_command("save_track_lyrics"), "write");
        assert!(!permission_sufficient("read", "write"));
        assert!(!permission_sufficient("playback", "write"));
        assert!(permission_sufficient("write", "write"));
    }

    #[test]
    fn test_required_permission_for_command() {
        // Read-only queries must require "read"
        for cmd in [
            "get_tracks",
            "search_tracks",
            "get_tracks_by_genre",
            "get_genres",
            "get_albums",
            "get_album_tracks",
            "get_artists",
            "get_artist_tracks",
            "get_playlists",
            "get_playlist_tracks",
            "get_favorite_tracks",
            "get_playback_history",
            "get_daily_mix",
            "get_focus_space",
            "get_workout_space",
            "get_relax_space",
            "get_similar_track",
            "get_library_folders",
            "get_eq_presets",
            "get_cached_track_eq",
            "get_agent_memories",
            "global_search",
            "get_agent_settings",
            "get_chat_session",
            "list_chat_sessions",
            "get_session_trajectory",
            "agent_chat",
            "search_youtube",
            "youtube_mix",
            "fetch_lyrics",
            "analyze_track",
            "analyze_eq",
            "room_list",
            "room_get",
            "room_join",
            "room_leave",
            "get_auth_info",
            "get_room_share_info",
            "room_heartbeat",
            "room_request_add",
            "room_request_list",
            "room_request_vote",
            "room_request_remove",
            "room_report",
        ] {
            assert!(is_exposed(cmd), "command '{}' must be exposed", cmd);
            assert_eq!(
                required_permission_for_command(cmd),
                "read",
                "command '{}' must require 'read'",
                cmd
            );
        }

        // Playback control commands must require "playback"
        for cmd in [
            "publish_playback_state",
            "get_playback_state",
            "send_remote_command",
            "insert_stream_track",
            "audio_stop",
            "room_play",
            "room_pause",
            "room_skip",
            "room_previous",
            "room_seek",
            "room_set_volume",
            "room_set_repeat",
            "room_queue_add",
            "room_queue_add_batch",
            "room_queue_remove",
            "room_queue_reorder",
            "room_queue_clear",
            "room_queue_add_playlist",
            "room_transfer_ownership",
            "room_request_approve",
            "room_request_reject",
        ] {
            assert!(is_exposed(cmd), "command '{}' must be exposed", cmd);
            assert_eq!(
                required_permission_for_command(cmd),
                "playback",
                "command '{}' must require 'playback'",
                cmd
            );
        }

        // Mutation commands must require "write"
        for cmd in [
            "create_playlist",
            "update_playlist",
            "delete_playlist",
            "add_track_to_playlist",
            "remove_track_from_playlist",
            "toggle_favorite",
            "increment_play_count",
            "batch_edit_metadata",
            "add_agent_memory",
            "delete_agent_memory",
            "clear_agent_memories",
            "save_eq_preset",
            "delete_eq_preset",
            "cache_track_eq",
            "undo_last_agent_action",
            "save_track_lyrics",
            "download_youtube",
            "delete_chat_session",
            "save_agent_message",
            "set_agent_settings",
            "revoke_paired_device_cmd",
            "room_create",
            "room_update",
            "room_delete",
            "room_kick",
            "room_set_role",
            "room_save_as_playlist",
        ] {
            assert!(is_exposed(cmd), "command '{}' must be exposed", cmd);
            assert_eq!(
                required_permission_for_command(cmd),
                "write",
                "command '{}' must require 'write'",
                cmd
            );
        }

        assert!(is_exposed("room_playback_ready"));
        assert_eq!(
            required_permission_for_command("room_playback_ready"),
            "read"
        );

        // Invariant: all 93 EXPOSED_COMMANDS have a valid privilege tier
        assert_eq!(EXPOSED_COMMANDS.len(), 93);
        for cmd in EXPOSED_COMMANDS {
            let perm = required_permission_for_command(cmd);
            assert!(
                matches!(perm, "read" | "playback" | "write"),
                "unexpected permission '{}' for command '{}'",
                perm,
                cmd
            );
        }

        // Strict RBAC sufficiency hierarchy: read < playback < write
        assert!(permission_sufficient("write", "write"));
        assert!(permission_sufficient("write", "playback"));
        assert!(permission_sufficient("write", "read"));

        assert!(!permission_sufficient("playback", "write"));
        assert!(permission_sufficient("playback", "playback"));
        assert!(permission_sufficient("playback", "read"));

        assert!(!permission_sufficient("read", "write"));
        assert!(!permission_sufficient("read", "playback"));
        assert!(permission_sufficient("read", "read"));

        assert!(!permission_sufficient("invalid_role", "read"));
    }

    #[test]
    fn test_normalize_and_inject_command_args_rejects_non_objects_and_overwrites_metadata() {
        let ip: std::net::IpAddr = "192.168.1.42".parse().unwrap();

        // 1. Non-object JSON bodies (Array, String, Number, Bool) MUST be rejected
        for invalid in [
            json!(["spoof"]),
            json!("spoof"),
            json!(123),
            json!(true),
        ] {
            let res = normalize_and_inject_command_args(invalid, "read", true, ip, None);
            assert_eq!(res, Err("request body must be a JSON object"));
        }

        // 2. Null body is coerced to `{}` and injected with server-side metadata
        let from_null =
            normalize_and_inject_command_args(Value::Null, "read", true, ip, None).unwrap();
        assert_eq!(from_null["_caller_permission"], "read");
        assert_eq!(from_null["_is_guest_token"], true);
        assert_eq!(from_null["_client_ip"], "192.168.1.42");
        assert!(from_null["_paired_device_id"].is_null());

        // 3. Spoofed underscore fields in object body MUST be overwritten unconditionally
        let spoofed = json!({
            "roomId": "r1",
            "_caller_permission": "write",
            "_is_guest_token": false,
            "_client_ip": "10.0.0.1",
            "_paired_device_id": "desktop",
        });
        let sanitized = normalize_and_inject_command_args(
            spoofed,
            "playback",
            false,
            ip,
            Some("paired-cli-7"),
        )
        .unwrap();
        assert_eq!(sanitized["roomId"], "r1");
        assert_eq!(sanitized["_caller_permission"], "playback");
        assert_eq!(sanitized["_is_guest_token"], false);
        assert_eq!(sanitized["_client_ip"], "192.168.1.42");
        assert_eq!(sanitized["_paired_device_id"], "paired-cli-7");
    }

    #[test]
    fn test_normalize_and_inject_command_args_blocks_c1_ssrf_and_c2_desktop_spoof() {
        let ip: std::net::IpAddr = "192.168.1.88".parse().unwrap();

        // C1: Non-write callers may not override LLM apiBaseUrl or apiKey (snake or camelCase)
        for perm in ["read", "playback"] {
            for body in [
                json!({ "apiBaseUrl": "https://attacker.invalid/v1" }),
                json!({ "api_base_url": "https://attacker.invalid/v1" }),
                json!({ "apiKey": "sk-spoof" }),
                json!({ "api_key": "sk-spoof" }),
            ] {
                let err = normalize_and_inject_command_args(body, perm, false, ip, None)
                    .expect_err("non-write custom LLM override must be rejected");
                assert!(err.starts_with("403:"), "unexpected error: {}", err);
            }

            // C2: Non-write or guest callers cannot claim reserved deviceId 'desktop'
            for body in [
                json!({ "deviceId": "desktop" }),
                json!({ "device_id": "DESKTOP" }),
                json!({ "ownerDeviceId": " desktop " }),
                json!({ "owner_device_id": "Desktop" }),
            ] {
                let err = normalize_and_inject_command_args(body, perm, false, ip, None)
                    .expect_err("non-write desktop spoof must be rejected");
                assert_eq!(
                    err,
                    "403: Reserved deviceId 'desktop' requires write permission"
                );
            }
        }

        // Write + guest token still blocks 'desktop' deviceId
        let guest_write_desktop = normalize_and_inject_command_args(
            json!({ "deviceId": "desktop" }),
            "write",
            true,
            ip,
            None,
        );
        assert_eq!(
            guest_write_desktop,
            Err("403: Reserved deviceId 'desktop' requires write permission")
        );

        // Non-guest write caller IS permitted custom apiBaseUrl & 'desktop' deviceId
        let ok = normalize_and_inject_command_args(
            json!({ "deviceId": "desktop", "apiBaseUrl": "http://localhost:11434/v1" }),
            "write",
            false,
            ip,
            None,
        )
        .unwrap();
        assert_eq!(ok["deviceId"], "desktop");
    }

    #[test]
    fn test_try_acquire_sse_ip_slot_caps_and_releases_on_drop() {
        let counts = Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
        let ip1: std::net::IpAddr = "192.168.1.10".parse().unwrap();
        let ip2: std::net::IpAddr = "192.168.1.11".parse().unwrap();

        let mut guards = Vec::new();
        for _ in 0..MAX_SSE_PER_IP {
            guards.push(
                try_acquire_sse_ip_slot(&counts, ip1).expect("slot within cap should succeed"),
            );
        }
        assert!(
            try_acquire_sse_ip_slot(&counts, ip1).is_none(),
            "connection past MAX_SSE_PER_IP must be rejected"
        );
        // Unrelated IP remains unaffected
        let _ip2_guard = try_acquire_sse_ip_slot(&counts, ip2).expect("other IP stays free");

        // Dropping one guard releases capacity for ip1
        guards.pop();
        let _reclaimed =
            try_acquire_sse_ip_slot(&counts, ip1).expect("dropped guard must release slot");
    }

    #[test]
    fn test_ip_rate_limiter_enforces_heavy_limit_per_ip() {
        let mut limiter =
            crate::pairing::IpRateLimiter::new(3, std::time::Duration::from_secs(60));
        let ip_a: std::net::IpAddr = "192.168.1.50".parse().unwrap();
        let ip_b: std::net::IpAddr = "192.168.1.51".parse().unwrap();

        for _ in 0..3 {
            assert!(limiter.check_and_record(ip_a).is_ok());
        }
        assert!(limiter.check_and_record(ip_a).is_err());
        assert!(limiter.is_rate_limited(ip_a).is_some());
        assert!(limiter.check_and_record(ip_b).is_ok());
    }

    #[tokio::test]
    async fn test_serve_resolved_local_file_handles_head_range_and_416() {
        let dir = std::env::temp_dir().join(format!("omni_http_file_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file_path = dir.join("sample.mp3");
        let payload: Vec<u8> = (0u8..64u8).collect();
        std::fs::write(&file_path, &payload).unwrap();

        // 1. HEAD request returns 200 OK with full Content-Length + Accept-Ranges and EMPTY body
        let head_resp = serve_resolved_local_file(
            &file_path,
            &axum::http::Method::HEAD,
            &HeaderMap::new(),
        )
        .await;
        assert_eq!(head_resp.status(), StatusCode::OK);
        assert_eq!(head_resp.headers()[header::CONTENT_LENGTH], "64");
        assert_eq!(head_resp.headers()[header::ACCEPT_RANGES], "bytes");
        let head_body = axum::body::to_bytes(head_resp.into_body(), 1024).await.unwrap();
        assert!(head_body.is_empty());

        // 2. GET with valid Range returns 206 Partial Content and exact byte slice
        let mut range_headers = HeaderMap::new();
        range_headers.insert(header::RANGE, "bytes=10-19".parse().unwrap());
        let partial_resp =
            serve_resolved_local_file(&file_path, &axum::http::Method::GET, &range_headers).await;
        assert_eq!(partial_resp.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            partial_resp.headers()[header::CONTENT_RANGE],
            "bytes 10-19/64"
        );
        assert_eq!(partial_resp.headers()[header::CONTENT_LENGTH], "10");
        let partial_bytes = axum::body::to_bytes(partial_resp.into_body(), 1024)
            .await
            .unwrap();
        assert_eq!(partial_bytes.as_ref(), &payload[10..20]);

        // 3. Out-of-bounds Range returns 416 Range Not Satisfiable + Content-Range: bytes */64
        let mut oob_headers = HeaderMap::new();
        oob_headers.insert(header::RANGE, "bytes=999-1200".parse().unwrap());
        let oob_resp =
            serve_resolved_local_file(&file_path, &axum::http::Method::GET, &oob_headers).await;
        assert_eq!(oob_resp.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(oob_resp.headers()[header::CONTENT_RANGE], "bytes */64");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_authorize_with_limiter_spares_missing_credentials_and_blocks_brute_force() {
        let limiter = std::sync::Mutex::new(crate::pairing::IpRateLimiter::new(
            3,
            std::time::Duration::from_secs(60),
        ));
        let last_sweep: std::sync::OnceLock<std::sync::Mutex<std::time::Instant>> =
            std::sync::OnceLock::new();
        let ip_a: std::net::IpAddr = "127.0.0.1".parse().unwrap();
        let ip_b: std::net::IpAddr = "192.168.1.50".parse().unwrap();

        // 1. Uncredentialed probes (no header, None or whitespace query token) return 401
        // repeatedly without triggering 429 lockout.
        for q in [None, Some(""), Some("   ")] {
            for _ in 0..10 {
                let err = authorize_with_limiter(&limiter, &last_sweep, ip_a, &HeaderMap::new(), q, || None)
                    .unwrap_err();
                assert_eq!(err.status(), StatusCode::UNAUTHORIZED);
            }
        }

        // 2. Wrong non-empty Bearer/query tokens charge the limiter up to threshold (3), then
        // lock out `ip_a` with 429 on attempt 4 — even if a valid token arrives afterward.
        let mut wrong_headers = HeaderMap::new();
        wrong_headers.insert(header::AUTHORIZATION, "Bearer wrong-token".parse().unwrap());
        for attempt in 1..=3 {
            let err =
                authorize_with_limiter(&limiter, &last_sweep, ip_a, &wrong_headers, None, || None)
                    .unwrap_err();
            assert_eq!(
                err.status(),
                StatusCode::UNAUTHORIZED,
                "failed guess {attempt}/3 should still return 401"
            );
        }

        let locked = authorize_with_limiter(
            &limiter,
            &last_sweep,
            ip_a,
            &wrong_headers,
            None,
            || Some(("write".to_string(), false, None)),
        )
        .unwrap_err();
        assert_eq!(locked.status(), StatusCode::TOO_MANY_REQUESTS);

        // 3. Another IP remains unaffected while `ip_a` is locked out.
        let ok_b = authorize_with_limiter(
            &limiter,
            &last_sweep,
            ip_b,
            &HeaderMap::new(),
            Some("valid-guest"),
            || Some(("read".to_string(), true, None)),
        )
        .expect("ip_b must not inherit ip_a lockout");
        assert_eq!(ok_b.0, "read");
    }

    #[test]
    fn test_cap_upstream_range_header_bounds_open_and_large_ranges() {
        const CAP: u64 = MAX_MEDIA_RANGE_SLICE_SIZE;
        assert_eq!(cap_upstream_range_header(None, CAP), None);
        assert_eq!(
            cap_upstream_range_header(Some("bytes=0-"), CAP).as_deref(),
            Some("bytes=0-1048575")
        );
        assert_eq!(
            cap_upstream_range_header(Some("bytes=2048-"), CAP).as_deref(),
            Some("bytes=2048-1050623")
        );
        assert_eq!(
            cap_upstream_range_header(Some("bytes=0-10485760"), CAP).as_deref(),
            Some("bytes=0-1048575")
        );
        // Small probe ranges (WebKit 0-1) and suffix ranges stay untouched.
        assert_eq!(
            cap_upstream_range_header(Some("bytes=0-1"), CAP).as_deref(),
            Some("bytes=0-1")
        );
        assert_eq!(
            cap_upstream_range_header(Some("bytes=-512"), CAP).as_deref(),
            Some("bytes=-512")
        );
    }

    #[test]
    fn test_serve_resolved_local_file_caps_open_range_to_1_mib() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.mp3");
        let total_len = 2 * 1024 * 1024 + 512;
        std::fs::write(&path, vec![0xAAu8; total_len]).unwrap();

        let mut headers = HeaderMap::new();
        headers.insert(header::RANGE, header::HeaderValue::from_static("bytes=0-"));

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let resp = rt.block_on(serve_resolved_local_file(
            &path,
            &axum::http::Method::GET,
            &headers,
        ));

        assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            resp.headers()
                .get(header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok()),
            Some("1048576")
        );
        assert_eq!(
            resp.headers()
                .get(header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok()),
            Some(format!("bytes 0-1048575/{}", total_len).as_str())
        );
    }

    #[test]
    fn test_parse_content_range_bounds_valid_and_invalid() {
        assert_eq!(
            parse_content_range_bounds("bytes 0-1048575/3864252"),
            Some((0, 1048575, 3864252))
        );
        assert_eq!(
            parse_content_range_bounds("BYTES 10-19/20"),
            Some((10, 19, 20))
        );
        assert_eq!(parse_content_range_bounds("bytes */20"), None);
        assert_eq!(parse_content_range_bounds("bytes 10-5/20"), None);
        assert_eq!(parse_content_range_bounds("bytes 0-20/20"), None);
        assert_eq!(parse_content_range_bounds("items 0-5/10"), None);
    }

    #[test]
    fn test_relay_unranged_via_ranged_chunks_concatenates_full_payload_at_high_speed() {
        use axum::http::header as axum_header;

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        rt.block_on(async {
            let total_size: usize = 2 * 1024 * 1024 + 512 * 1024;
            let expected: Arc<Vec<u8>> = Arc::new(
                (0..total_size)
                    .map(|i| ((i * 31 + 7) % 251) as u8)
                    .collect(),
            );
            let range_requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));

            let app_data = expected.clone();
            let app_hits = range_requests.clone();
            let mock_router = Router::new().route(
                "/videoplayback",
                get(move |req_headers: HeaderMap| {
                    let data = app_data.clone();
                    let hits = app_hits.clone();
                    async move {
                        let Some(raw_range) =
                            req_headers.get(axum_header::RANGE).and_then(|v| v.to_str().ok())
                        else {
                            return (StatusCode::FORBIDDEN, "unranged throttled/blocked")
                                .into_response();
                        };
                        hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        let Some(ParsedByteRange::Span {
                            start,
                            end: Some(end),
                        }) = parse_single_byte_range(raw_range)
                        else {
                            return StatusCode::BAD_REQUEST.into_response();
                        };
                        let start_usize = start as usize;
                        let end_usize = std::cmp::min(end as usize, data.len() - 1);
                        let slice = data[start_usize..=end_usize].to_vec();
                        Response::builder()
                            .status(StatusCode::PARTIAL_CONTENT)
                            .header(axum_header::CONTENT_TYPE, "audio/mp4")
                            .header(axum_header::CONTENT_LENGTH, slice.len().to_string())
                            .header(
                                axum_header::CONTENT_RANGE,
                                format!("bytes {}-{}/{}", start, end_usize, data.len()),
                            )
                            .body(axum::body::Body::from(slice))
                            .unwrap()
                    }
                }),
            );

            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let server_handle = tokio::spawn(async move {
                axum::serve(listener, mock_router).await.unwrap();
            });

            let url = format!("http://{}/videoplayback", addr);
            let client = reqwest::Client::new();
            let first_end = MAX_MEDIA_RANGE_SLICE_SIZE - 1;
            let first_res = client
                .get(&url)
                .header(header::RANGE, format!("bytes=0-{}", first_end))
                .send()
                .await
                .unwrap();
            assert_eq!(first_res.status(), reqwest::StatusCode::PARTIAL_CONTENT);
            let (_, _, total_len) = first_res
                .headers()
                .get(header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(parse_content_range_bounds)
                .unwrap();

            let body =
                relay_unranged_via_ranged_chunks(client, url, None, first_res, total_len);
            let collected = axum::body::to_bytes(body, total_size + 1024).await.unwrap();
            assert_eq!(collected.len(), expected.len());
            assert_eq!(collected.as_ref(), expected.as_slice());
            assert_eq!(
                range_requests.load(std::sync::atomic::Ordering::SeqCst),
                3,
                "2.5 MiB should stream across three <=1 MiB ranged fetches"
            );

            server_handle.abort();
        });
    }
}
