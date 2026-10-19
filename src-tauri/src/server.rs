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

use std::net::SocketAddr;
use std::sync::Arc;

use axum::{
    extract::{Path, Query, State, WebSocketUpgrade},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};
use tokio::sync::broadcast;

/// Default loopback port for the HTTP API.
pub const DEFAULT_PORT: u16 = 37711;

#[derive(Clone)]
pub struct ServerState {
    pub app: AppHandle,
    pub token: String,
    /// Fan-out of backend events to every connected browser.
    pub events: broadcast::Sender<String>,
    /// Ephemeral PAKE pairing sessions for remote CLI agents.
    pub pairing_state: crate::pairing::PairingState,
}

/// Handle kept in Tauri state so the frontend can report the URL/token.
pub struct ServerHandle {
    pub token: String,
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
fn bind_addr(lan: bool) -> SocketAddr {
    let host = if lan { [0, 0, 0, 0] } else { [127, 0, 0, 1] };
    SocketAddr::from((host, DEFAULT_PORT))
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
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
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

/// Authorize a request and return the effective permission level.
///
/// The legacy file token grants full `write` access. Paired device tokens are
/// capped at the level stored when they were paired (`read`, `playback`, or
/// `write`). Returns `None` when no valid credential is present.
fn authorize(
    state: &ServerState,
    headers: &HeaderMap,
    query_token: Option<&str>,
) -> Option<String> {
    let check_token = |t: &str| {
        let t = t.trim();
        if token_matches(&state.token, t) {
            return Some("write".to_string());
        }
        crate::pairing::verify_device_token(&state.app, t).map(|(_, perm)| perm)
    };

    if let Some(v) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        if let Some(t) = v.strip_prefix("Bearer ") {
            if let Some(perm) = check_token(t) {
                return Some(perm);
            }
        }
    }
    // EventSource and <img>/<audio> cannot set headers, so those routes accept
    // the token as a query parameter instead.
    query_token.and_then(check_token)
}

/// Whether `have` meets or exceeds `need`.
///
/// Levels: `read` < `playback` < `write`.
fn permission_sufficient(have: &str, need: &str) -> bool {
    match (have, need) {
        ("write", _) => true,
        ("playback", "playback") | ("playback", "read") => true,
        ("read", "read") => true,
        _ => false,
    }
}

/// Minimum permission required for each exposed HTTP command.
fn required_permission_for_command(cmd: &str) -> &'static str {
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
        | "get_agent_memories"
        | "global_search"
        | "get_agent_settings"
        | "get_chat_session"
        | "save_agent_message"
        | "agent_chat"
        | "search_youtube"
        | "fetch_lyrics"
        | "analyze_track"
        | "analyze_eq" => "read",
        // Playback control and anything that directly changes the queue.
        "publish_playback_state"
        | "get_playback_state"
        | "send_remote_command"
        | "youtube_mix"
        | "insert_stream_track" => "playback",
        // Everything else mutates the library or settings.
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
    // native work done on the browser's behalf
    "search_youtube",
    "youtube_mix",
    "download_youtube",
    "fetch_lyrics",
    "insert_stream_track",
    "agent_chat",
    "get_chat_session",
    "save_agent_message",
    "analyze_track",
    "analyze_eq",
    // cross-device playback (Spotify-Connect style)
    "get_agent_settings",
    "set_agent_settings",
    "publish_playback_state",
    "get_playback_state",
    "send_remote_command",
    // paired-device management
    "revoke_paired_device_cmd",
];

pub fn is_exposed(cmd: &str) -> bool {
    EXPOSED_COMMANDS.contains(&cmd)
}

async fn command_handler(
    State(state): State<Arc<ServerState>>,
    axum::extract::Path(cmd): axum::extract::Path<String>,
    headers: HeaderMap,
    Json(args): Json<Value>,
) -> Response {
    let permission = match authorize(&state, &headers, None) {
        Some(p) => p,
        None => return unauthorized(),
    };
    if !is_exposed(&cmd) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": format!("command '{}' is not exposed over HTTP", cmd) })),
        )
            .into_response();
    }
    let required = required_permission_for_command(&cmd);
    if !permission_sufficient(&permission, required) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": format!("command '{}' requires '{}' permission, have '{}'", cmd, required, permission)
            })),
        )
            .into_response();
    }

    match crate::server_dispatch::dispatch(&state.app, &cmd, args).await {
        Ok(value) => (StatusCode::OK, Json(value)).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response(),
    }
}

// ── Server-sent events ───────────────────────────────────────────────

/// Upper bound on simultaneous event streams. Each browser tab holds one open
/// indefinitely; without a cap, reloads and crashed tabs accumulate.
const MAX_EVENT_STREAMS: usize = 32;

async fn events_handler(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Response {
    if authorize(&state, &headers, q.token.as_deref()).is_none() {
        return unauthorized();
    }
    if state.events.receiver_count() >= MAX_EVENT_STREAMS {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "too many event streams" })),
        )
            .into_response();
    }

    use futures_util_shim::stream_from_broadcast;
    let rx = state.events.subscribe();
    let body = axum::body::Body::from_stream(stream_from_broadcast(rx));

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
    use tokio_stream::wrappers::{BroadcastStream, IntervalStream};
    use tokio_stream::{Stream, StreamExt};

    /// SSE comment sent periodically so a dead peer is detected.
    ///
    /// Without it a stream with no events never writes to the socket, so a
    /// closed tab is never noticed and its connection lives forever. Those
    /// leaked connections accumulated until the server stopped answering.
    const KEEPALIVE_SECONDS: u64 = 15;

    pub fn stream_from_broadcast(
        rx: broadcast::Receiver<String>,
    ) -> impl Stream<Item = Result<Vec<u8>, std::io::Error>> {
        let events = BroadcastStream::new(rx).map(|msg| match msg {
            Ok(payload) => Ok(format!("data: {}\n\n", payload).into_bytes()),
            // A lagging client simply misses frames; keep the stream alive.
            Err(_) => Ok(b": lagged\n\n".to_vec()),
        });

        let keepalive = IntervalStream::new(tokio::time::interval(Duration::from_secs(
            KEEPALIVE_SECONDS,
        )))
        .map(|_| Ok(b": ping\n\n".to_vec()));

        events.merge(keepalive)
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
    headers: HeaderMap,
    Query(q): Query<FileQuery>,
) -> Response {
    if authorize(&state, &headers, q.token.as_deref()).is_none() {
        return unauthorized();
    }
    // Reuses the exact allowlist + range logic the omni:// handler uses, so
    // the HTTP route cannot read anything the WebView route could not.
    let resp = crate::serve_local_file(&state.app, &q.path, headers.get(header::RANGE));
    // Same `http::Response`, just re-bodied for axum.
    let (parts, bytes) = resp.into_parts();
    Response::from_parts(parts, axum::body::Body::from(bytes))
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
    headers: HeaderMap,
    Query(q): Query<StreamQuery>,
) -> Response {
    if authorize(&state, &headers, q.token.as_deref()).is_none() {
        return unauthorized();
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

    let mut last_conn_err: Option<String> = None;
    let mut upstream_res: Option<reqwest::Response> = None;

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

        let mut upstream = upstream_client().get(&url);
        if let Some(range) = headers.get(header::RANGE) {
            upstream = upstream.header(header::RANGE, range);
        }

        match upstream.send().await {
            Ok(r) if r.status().is_success() => {
                upstream_res = Some(r);
                break;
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

    let status = StatusCode::from_u16(res.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut builder = Response::builder().status(status);
    for name in FORWARDED_UPSTREAM_HEADERS {
        if let Some(value) = res.headers().get(name) {
            builder = builder.header(name, value);
        }
    }

    builder
        .body(axum::body::Body::from_stream(res.bytes_stream()))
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
/// Only an already-authenticated caller (the desktop UI or a paired device)
/// can create a pairing code. The resulting short code is shown to the user,
/// and the CLI proves possession of it over the WebSocket route below.
async fn start_pairing_handler(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Json(req): Json<crate::pairing::StartPairingRequest>,
) -> Response {
    // Only the desktop owner (legacy file token) may create pairing codes.
    match authorize(&state, &headers, None).as_deref() {
        Some("write") => {}
        _ => return unauthorized(),
    }
    let resp = crate::pairing::start_pairing(&state.pairing_state, req);
    (StatusCode::OK, Json(resp)).into_response()
}

#[derive(Deserialize)]
struct PairingSessionQuery {
    code: String,
}

/// Look up a pending pairing session by its short code.
///
/// The CLI needs the session id to open the WebSocket; the user only sees the
/// short code, so this unauthenticated lookup bridges the two. Knowing the id
/// is useless without the code, which is the PAKE secret.
async fn pairing_session_lookup_handler(
    State(state): State<Arc<ServerState>>,
    Query(q): Query<PairingSessionQuery>,
) -> Response {
    match state.pairing_state.find_session_by_code(&q.code) {
        Some(session_id) => {
            (StatusCode::OK, Json(json!({ "session_id": session_id }))).into_response()
        }
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "unknown or expired pairing code" })),
        )
            .into_response(),
    }
}

/// WebSocket upgrade for a pending pairing session.
async fn pairing_ws_handler(
    State(state): State<Arc<ServerState>>,
    Path(session_id): Path<String>,
    ws: WebSocketUpgrade,
) -> Response {
    ws.on_upgrade(move |socket| {
        crate::pairing::handle_pairing_socket(
            state.app.clone(),
            state.pairing_state.clone(),
            session_id,
            socket,
        )
    })
}

// ── Static UI ────────────────────────────────────────────────────────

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
    let mut path = uri.path().to_string();
    if path == "/" || path.is_empty() {
        path = "/index.html".to_string();
    }

    let resolver = state.app.asset_resolver();
    let asset = resolver.get(path.clone()).or_else(|| {
        // SPA fallback: unknown non-asset routes render the app shell.
        if path.contains('.') {
            None
        } else {
            resolver.get("/index.html".to_string())
        }
    });

    match asset {
        Some(a) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, a.mime_type)
            .header(header::CACHE_CONTROL, cache_control_for(&path))
            .body(axum::body::Body::from(a.bytes))
            .unwrap(),
        None => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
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
        .route("/api/pairing/session", get(pairing_session_lookup_handler))
        .route("/api/pairing/{session_id}", get(pairing_ws_handler))
        // Anything not under /api is the web UI.
        .fallback(get(static_handler))
        // The token is the actual access control; CORS stays permissive so a
        // dev server on another port can talk to the app.
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods(Any)
                .allow_headers(Any),
        )
        .with_state(state)
}

/// Start the API. Binds loopback, or every interface when LAN access is on.
pub fn start(app: AppHandle) -> Result<(), String> {
    let token = load_or_create_token(&app)?;
    let (events, _) = broadcast::channel::<String>(256);
    let lan = crate::app_settings::lan_access(&app);

    app.manage(ServerHandle {
        token: token.clone(),
        port: DEFAULT_PORT,
        lan,
        events: events.clone(),
    });

    let pairing_state = crate::pairing::PairingState::new();
    app.manage(pairing_state.clone());

    let state = Arc::new(ServerState {
        app: app.clone(),
        token,
        events,
        pairing_state,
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
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(4)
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
                let addr = bind_addr(lan);
                match tokio::net::TcpListener::bind(addr).await {
                    Ok(listener) => {
                        if lan {
                            log::warn!(
                                "Omni HTTP API is reachable from the LAN on http://{}:{} — \
                                 any device with the bearer token can use this library",
                                lan_ip().unwrap_or_else(|| "<this machine>".into()),
                                DEFAULT_PORT
                            );
                        } else {
                            log::info!("Omni HTTP API listening on http://{}", addr);
                        }
                        if let Err(e) = axum::serve(listener, router(state)).await {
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
#[tauri::command]
pub fn get_server_info(app: AppHandle, handle: tauri::State<'_, ServerHandle>) -> Value {
    let want_lan = crate::app_settings::lan_access(&app);
    let ip = if handle.lan { lan_ip() } else { None };

    json!({
        "port": handle.port,
        "token": handle.token,
        "url": format!("http://127.0.0.1:{}", handle.port),
        "lan": handle.lan,
        "lanEnabled": want_lan,
        "lanPending": want_lan != handle.lan,
        "lanIp": ip,
        // Ready to paste into another device's address bar: the token has to
        // ride along on first load or the page renders an empty library.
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

/// Open the web UI in the user's default browser, token included.
///
/// Saves the user from hunting for the token file — the reason a bare visit to
/// the port previously showed an empty library and a bearer-token error.
#[tauri::command]
pub fn open_web_ui(handle: tauri::State<'_, ServerHandle>) -> Result<String, String> {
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
        let local = bind_addr(false);
        assert!(
            local.ip().is_loopback(),
            "default must stay on loopback, got {}",
            local.ip()
        );
        assert_eq!(local.port(), DEFAULT_PORT);
    }

    #[test]
    fn test_bind_addr_covers_every_interface_when_lan_is_on() {
        let lan = bind_addr(true);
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
}
