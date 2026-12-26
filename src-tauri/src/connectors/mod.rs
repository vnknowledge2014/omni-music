//! GAP 0.1.0-rc.1 in-process domain connectors for Omni Music.
//!
//! Covers all 7 branches (`library`, `audio`, `sync`, `rooms`, `media`, `librarian`, `system`),
//! preserving exact RBAC parity with `server.rs` and desktop-only confinement across all
//! 131 Tauri commands + 8 Agent-only tools = 139 GAP-QL operations.

pub mod audio;
pub mod librarian;
pub mod library;
pub mod media;
pub mod rooms;
pub mod sync;
pub mod system;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use futures_util::stream;
use gap_core::clock::Clock;
use gap_core::error::{GapResult, NgcErrorCode, NgcErrorInfo};
use gap_core::ids::{BranchId, OperationId};
use gap_core::joingraph::{JoinCardinality, JoinEdge, JoinKeyPair, JoinStatus, JoinStrategy};
use gap_core::snapshot::{Protocol as SnapshotProtocol, TrustTier};
use gap_exec::tasks::TaskEngine;
use gap_ngc_sdk::connector::{BoxStream, NgcResult};
use gap_ngc_sdk::error::{json_map_to_prost_struct, prost_struct_to_json_map};
use gap_proto::ngc::v1::{
    Capabilities, Complete, ConnectorDescription, DescribeResponse, Example, Limits, MetaSummary,
    MutationOutcome, MutateResponse, OpKind as ProtoOpKind, OperationDescriptor, Protocol,
    QueryResponse, RowSetChunk, Selection as ProtoSelection, SelectionField as ProtoSelectionField,
    SideEffectHint, query_response,
};
use gap_store::sqlite::SqliteContextStore;
use serde_json::{Map as JsonMap, Value};
use tauri::Manager;
use tokio::sync::broadcast;

use crate::gap_gateway::{
    BranchRegistration, OmniGapEngine, OmniGapStores, current_caller_ctx, sanitize_json_args_c1_c2,
};

pub(crate) type HeadlessEventEmitter = Arc<dyn Fn(&str, Value) + Send + Sync>;

pub type MediaCancelHook = Arc<dyn Fn(&str) + Send + Sync>;
pub type FederationToggleHook = Arc<dyn Fn(bool) + Send + Sync>;
pub type FederationTokenHook = Arc<dyn Fn(Option<&str>) + Send + Sync>;

/// Shared runtime service container usable in Tauri desktop, embedded HTTP server,
/// and isolated headless `TempDir` integration tests.
pub struct OmniRuntimeHandles {
    pub app_handle: Option<tauri::AppHandle>,
    pub headless_db: Option<Arc<crate::db::DbState>>,
    pub headless_db_config: Arc<crate::DbConfig>,
    pub headless_watcher: Arc<crate::WatcherState>,
    pub headless_room_state: Arc<crate::room::RoomState>,
    pub headless_playback_sync: Arc<crate::playback_sync::PlaybackSyncState>,
    pub headless_pairing: Arc<crate::pairing::PairingState>,
    pub headless_streamer: Arc<crate::streamer::StreamerState>,
    pub headless_pending_deep_link: Arc<crate::PendingDeepLink>,
    pub headless_server_handle: Arc<Mutex<Option<crate::server::ServerHandle>>>,
    pub headless_laya_daemon: Arc<crate::system_one_daemon::LayaDaemonState>,
    pub headless_os_controls: Arc<crate::media_controls::OSControlsState>,
    pub app_data_dir: PathBuf,
    pub events_tx: broadcast::Sender<(String, Value)>,
    pub context_store: Arc<RwLock<Option<Arc<SqliteContextStore>>>>,
    pub task_engine: Arc<RwLock<Option<Arc<TaskEngine>>>>,
    pub gap_engine: Arc<RwLock<Option<std::sync::Weak<OmniGapEngine>>>>,
    pub media_cancel_hook: Arc<RwLock<Option<MediaCancelHook>>>,
    pub federation_inbound_enabled: Arc<AtomicBool>,
    pub federation_inbound_initialized: Arc<AtomicBool>,
    pub federation_peer_token: Arc<RwLock<Option<String>>>,
    pub federation_toggle_hook: Arc<RwLock<Option<FederationToggleHook>>>,
    pub federation_token_hook: Arc<RwLock<Option<FederationTokenHook>>>,
    pub(crate) headless_emitter: HeadlessEventEmitter,
}

impl OmniRuntimeHandles {
    /// Wraps a live Tauri application handle without opening extra DB connections.
    #[must_use]
    pub fn from_app(app: tauri::AppHandle) -> Arc<Self> {
        let app_data_dir = crate::effective_app_data_dir(&app).unwrap_or_default();
        let db_path = app
            .try_state::<crate::DbConfig>()
            .map(|c| c.db_path.clone())
            .unwrap_or_else(|| app_data_dir.join("library.db"));
        let (events_tx, _) = broadcast::channel(256);
        let events_tx_clone = events_tx.clone();
        let headless_emitter: HeadlessEventEmitter =
            Arc::new(move |ev, payload| {
                let _ = events_tx_clone.send((ev.to_owned(), payload));
            });

        Arc::new(Self {
            app_handle: Some(app),
            headless_db: None,
            headless_db_config: Arc::new(crate::DbConfig { db_path }),
            headless_watcher: Arc::new(crate::WatcherState {
                watched_paths: Mutex::new(Vec::new()),
                watcher: Mutex::new(None),
            }),
            headless_room_state: Arc::new(crate::room::RoomState::default()),
            headless_playback_sync: Arc::new(crate::playback_sync::PlaybackSyncState::default()),
            headless_pairing: Arc::new(crate::pairing::PairingState::new()),
            headless_streamer: Arc::new(crate::streamer::StreamerState::new()),
            headless_pending_deep_link: Arc::new(crate::PendingDeepLink {
                url: Mutex::new(None),
            }),
            headless_server_handle: Arc::new(Mutex::new(None)),
            headless_laya_daemon: Arc::new(crate::system_one_daemon::LayaDaemonState::new()),
            headless_os_controls: Arc::new(crate::media_controls::OSControlsState::empty()),
            app_data_dir,
            events_tx,
            context_store: Arc::new(RwLock::new(None)),
            task_engine: Arc::new(RwLock::new(None)),
            gap_engine: Arc::new(RwLock::new(None)),
            media_cancel_hook: Arc::new(RwLock::new(None)),
            federation_inbound_enabled: Arc::new(AtomicBool::new(false)),
            federation_inbound_initialized: Arc::new(AtomicBool::new(false)),
            federation_peer_token: Arc::new(RwLock::new(None)),
            federation_toggle_hook: Arc::new(RwLock::new(None)),
            federation_token_hook: Arc::new(RwLock::new(None)),
            headless_emitter,
        })
    }

    /// Creates an isolated headless runtime rooted inside `dir` (never touches host app DB).
    pub fn for_test(dir: &Path) -> Result<Arc<Self>, String> {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let db_path = dir.join("library.db");
        let conn = crate::db::open_db(&db_path).map_err(|e| e.to_string())?;
        crate::db::init_db(&conn).map_err(|e| e.to_string())?;
        let readers = crate::db::ReadOnlyPool::new(&db_path, 4).map_err(|e| e.to_string())?;
        let db = Arc::new(crate::db::DbState::new(conn, readers));
        let (events_tx, _) = broadcast::channel(256);
        let (sse_tx, _) = broadcast::channel::<String>(64);
        let mock_server = crate::server::ServerHandle {
            token: "test-master-token".to_owned(),
            guest_token: Arc::new(RwLock::new("test-guest-token".to_owned())),
            port: 39_999,
            lan: false,
            events: sse_tx,
        };
        let headless_server_handle = Arc::new(Mutex::new(Some(mock_server)));
        let gap_engine: Arc<RwLock<Option<std::sync::Weak<OmniGapEngine>>>> =
            Arc::new(RwLock::new(None));
        let srv_clone = Arc::clone(&headless_server_handle);
        let tx_clone = events_tx.clone();
        let eng_clone = Arc::clone(&gap_engine);
        let headless_emitter: HeadlessEventEmitter =
            Arc::new(move |ev, payload| {
                if let Some(eng) = eng_clone
                    .read()
                    .ok()
                    .and_then(|g| g.as_ref().and_then(std::sync::Weak::upgrade))
                {
                    Self::invalidate_engine_cache_for_event(&eng, ev);
                }
                if !crate::is_host_local_event(ev) {
                    if let Ok(guard) = srv_clone.lock() {
                        if let Some(ref h) = *guard {
                            if let Ok(frame) = serde_json::to_string(&serde_json::json!({
                                "event": ev,
                                "payload": payload,
                            })) {
                                let _ = h.events.send(frame);
                            }
                        }
                    }
                }
                let _ = tx_clone.send((ev.to_owned(), payload));
            });

        Ok(Arc::new(Self {
            app_handle: None,
            headless_db: Some(db),
            headless_db_config: Arc::new(crate::DbConfig { db_path }),
            headless_watcher: Arc::new(crate::WatcherState {
                watched_paths: Mutex::new(Vec::new()),
                watcher: Mutex::new(None),
            }),
            headless_room_state: Arc::new(crate::room::RoomState::default()),
            headless_playback_sync: Arc::new(crate::playback_sync::PlaybackSyncState::default()),
            headless_pairing: Arc::new(crate::pairing::PairingState::new()),
            headless_streamer: Arc::new(crate::streamer::StreamerState::new()),
            headless_pending_deep_link: Arc::new(crate::PendingDeepLink {
                url: Mutex::new(None),
            }),
            headless_server_handle,
            headless_laya_daemon: Arc::new(crate::system_one_daemon::LayaDaemonState::new()),
            headless_os_controls: Arc::new(crate::media_controls::OSControlsState::empty()),
            app_data_dir: dir.to_path_buf(),
            events_tx,
            context_store: Arc::new(RwLock::new(None)),
            task_engine: Arc::new(RwLock::new(None)),
            gap_engine,
            media_cancel_hook: Arc::new(RwLock::new(None)),
            federation_inbound_enabled: Arc::new(AtomicBool::new(false)),
            federation_inbound_initialized: Arc::new(AtomicBool::new(false)),
            federation_peer_token: Arc::new(RwLock::new(None)),
            federation_toggle_hook: Arc::new(RwLock::new(None)),
            federation_token_hook: Arc::new(RwLock::new(None)),
            headless_emitter,
        }))
    }

    pub fn set_media_cancel_hook(&self, hook: MediaCancelHook) {
        if let Ok(mut guard) = self.media_cancel_hook.write() {
            *guard = Some(hook);
        }
    }

    pub fn trigger_media_cancel(&self, task_id: &str) {
        if let Ok(guard) = self.media_cancel_hook.read() {
            if let Some(ref hook) = *guard {
                hook(task_id);
            }
        }
    }

    /// Registers a runtime callback invoked whenever inbound federation is toggled.
    pub fn set_federation_toggle_hook(&self, hook: FederationToggleHook) {
        if let Ok(mut guard) = self.federation_toggle_hook.write() {
            *guard = Some(hook);
        }
    }

    /// Registers a runtime callback invoked whenever the federation peer bearer token changes.
    pub fn set_federation_token_hook(&self, hook: FederationTokenHook) {
        if let Ok(mut guard) = self.federation_token_hook.write() {
            *guard = Some(hook);
        }
    }

    #[must_use]
    pub fn has_federation_inbound_state(&self) -> bool {
        self.federation_inbound_initialized.load(Ordering::Acquire)
    }

    #[must_use]
    pub fn is_federation_inbound_enabled(&self) -> bool {
        self.federation_inbound_enabled.load(Ordering::Acquire)
    }

    /// Updates in-memory inbound federation state and notifies the registered toggle hook.
    pub fn set_federation_inbound_enabled(&self, enabled: bool) {
        self.federation_inbound_enabled
            .store(enabled, Ordering::Release);
        self.federation_inbound_initialized
            .store(true, Ordering::Release);
        if let Ok(guard) = self.federation_toggle_hook.read() {
            if let Some(ref hook) = *guard {
                hook(enabled);
            }
        }
    }

    #[must_use]
    pub fn federation_peer_token(&self) -> Option<String> {
        self.federation_peer_token
            .read()
            .ok()
            .and_then(|g| g.clone())
    }

    /// Updates the in-memory federation peer bearer token, registers it with redactors,
    /// and notifies the registered token hook.
    pub fn set_federation_peer_token(&self, token: Option<String>) {
        let cleaned = token
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty());
        if let Some(ref tok) = cleaned {
            crate::secrets::register_redactor_secret(tok);
            if let Some(engine) = self.gap_engine() {
                engine.register_secret(tok);
            }
        }
        if let Ok(mut guard) = self.federation_peer_token.write() {
            *guard = cleaned.clone();
        }
        if let Ok(guard) = self.federation_token_hook.read() {
            if let Some(ref hook) = *guard {
                hook(cleaned.as_deref());
            }
        }
    }

    pub fn set_gap_engine(&self, engine: std::sync::Weak<OmniGapEngine>) {
        if let Ok(mut guard) = self.gap_engine.write() {
            *guard = Some(engine);
        }
    }

    #[must_use]
    pub fn gap_engine(&self) -> Option<Arc<OmniGapEngine>> {
        self.gap_engine
            .read()
            .ok()
            .and_then(|g| g.as_ref().and_then(std::sync::Weak::upgrade))
    }

    pub fn set_gateway_handles(&self, context: Arc<SqliteContextStore>, tasks: Arc<TaskEngine>) {
        if let Ok(mut guard) = self.context_store.write() {
            *guard = Some(context);
        }
        if let Ok(mut guard) = self.task_engine.write() {
            *guard = Some(tasks);
        }
    }

    pub fn context_store(&self) -> Option<Arc<SqliteContextStore>> {
        self.context_store.read().ok().and_then(|g| g.clone())
    }

    pub fn task_engine(&self) -> Option<Arc<TaskEngine>> {
        self.task_engine.read().ok().and_then(|g| g.clone())
    }

    pub fn app_data_dir(&self) -> PathBuf {
        if let Some(ref app) = self.app_handle {
            crate::effective_app_data_dir(app).unwrap_or_else(|_| self.app_data_dir.clone())
        } else {
            self.app_data_dir.clone()
        }
    }

    pub fn db_path(&self) -> PathBuf {
        if let Some(ref app) = self.app_handle {
            if let Some(cfg) = app.try_state::<crate::DbConfig>() {
                return cfg.db_path.clone();
            }
        }
        self.headless_db_config.db_path.clone()
    }

    pub(crate) fn invalidate_engine_cache_for_event(eng: &OmniGapEngine, event: &str) {
        let branches: &[&str] = match event {
            "library-updated"
            | "audio-library-updated"
            | "metadata_fixed"
            | "playlists_changed"
            | "playlist-updated"
            | "favorites-updated"
            | "agent-favorite-toggled"
            | "lyrics-updated"
            | "apply-lyrics"
            | "library-folders-changed" => &["library"],
            "custom_presets_changed" | "agent-audio-eq" => &["audio"],
            "agent-memories-changed" | "agent-chat-sessions-changed" => &["librarian"],
            "system-settings-changed" => &["system"],
            ev if ev.starts_with("room-") || ev == "agent-room-action" => &["rooms"],
            _ => &[],
        };
        for branch in branches {
            if let Ok(bid) = BranchId::new(*branch) {
                eng.invalidate_response_cache_branch(&bid);
            }
        }
    }

    pub fn invalidate_cache_for_event(&self, event: &str) {
        if let Some(eng) = self.gap_engine() {
            Self::invalidate_engine_cache_for_event(&eng, event);
        }
    }

    pub fn emit_event(&self, event: &str, payload: Value) {
        self.invalidate_cache_for_event(event);
        if let Some(ref app) = self.app_handle {
            use tauri::Emitter as _;
            let _ = app.emit(event, payload.clone());
        } else if !crate::is_host_local_event(event) {
            if let Ok(guard) = self.headless_server_handle.lock() {
                if let Some(ref srv) = *guard {
                    if let Ok(frame) = serde_json::to_string(&serde_json::json!({
                        "event": event,
                        "payload": payload,
                    })) {
                        let _ = srv.events.send(frame);
                    }
                }
            }
        }
        let _ = self.events_tx.send((event.to_owned(), payload));
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<(String, Value)> {
        self.events_tx.subscribe()
    }

    pub fn with_db_conn<R>(
        &self,
        f: impl FnOnce(&rusqlite::Connection) -> Result<R, String>,
    ) -> Result<R, String> {
        if let Some(ref app) = self.app_handle {
            let db = app
                .try_state::<crate::db::DbState>()
                .ok_or_else(|| "Failed to get DbState".to_string())?;
            let conn = db.conn.lock().map_err(|_| "Failed to lock database".to_string())?;
            return f(&conn);
        }
        let db = self
            .headless_db
            .as_ref()
            .ok_or_else(|| "Database not initialized".to_string())?;
        let conn = db.conn.lock().map_err(|_| "Failed to lock database".to_string())?;
        f(&conn)
    }

    pub fn with_db_conn_mut<R>(
        &self,
        f: impl FnOnce(&mut rusqlite::Connection) -> Result<R, String>,
    ) -> Result<R, String> {
        if let Some(ref app) = self.app_handle {
            let db = app
                .try_state::<crate::db::DbState>()
                .ok_or_else(|| "Failed to get DbState".to_string())?;
            let mut conn = db.conn.lock().map_err(|_| "Failed to lock database".to_string())?;
            return f(&mut conn);
        }
        let db = self
            .headless_db
            .as_ref()
            .ok_or_else(|| "Database not initialized".to_string())?;
        let mut conn = db.conn.lock().map_err(|_| "Failed to lock database".to_string())?;
        f(&mut conn)
    }

    pub fn with_db_reader<R>(
        &self,
        f: impl FnOnce(&rusqlite::Connection) -> Result<R, String>,
    ) -> Result<R, String> {
        if let Some(ref app) = self.app_handle {
            let db = app
                .try_state::<crate::db::DbState>()
                .ok_or_else(|| "Failed to get DbState".to_string())?;
            let conn = db.reader().map_err(|e| e.to_string())?;
            return f(&conn);
        }
        let db = self
            .headless_db
            .as_ref()
            .ok_or_else(|| "Database not initialized".to_string())?;
        let conn = db.reader().map_err(|e| e.to_string())?;
        f(&conn)
    }

    pub fn room_state(&self) -> crate::room::RoomState {
        if let Some(ref app) = self.app_handle {
            if let Some(st) = app.try_state::<crate::room::RoomState>() {
                return st.inner().clone();
            }
        }
        (*self.headless_room_state).clone()
    }

    pub fn pairing_state(&self) -> crate::pairing::PairingState {
        if let Some(ref app) = self.app_handle {
            if let Some(st) = app.try_state::<crate::pairing::PairingState>() {
                return st.inner().clone();
            }
        }
        (*self.headless_pairing).clone()
    }

    pub fn with_playback_sync<R>(&self, f: impl FnOnce(&crate::playback_sync::PlaybackSyncState) -> R) -> R {
        if let Some(ref app) = self.app_handle {
            if let Some(st) = app.try_state::<crate::playback_sync::PlaybackSyncState>() {
                return f(st.inner());
            }
        }
        f(&self.headless_playback_sync)
    }

    pub fn with_watcher<R>(&self, f: impl FnOnce(&crate::WatcherState) -> R) -> R {
        if let Some(ref app) = self.app_handle {
            if let Some(st) = app.try_state::<crate::WatcherState>() {
                return f(st.inner());
            }
        }
        f(&self.headless_watcher)
    }

    pub fn with_pending_deep_link<R>(&self, f: impl FnOnce(&crate::PendingDeepLink) -> R) -> R {
        if let Some(ref app) = self.app_handle {
            if let Some(st) = app.try_state::<crate::PendingDeepLink>() {
                return f(st.inner());
            }
        }
        f(&self.headless_pending_deep_link)
    }

    pub fn with_os_controls<R>(&self, f: impl FnOnce(&crate::media_controls::OSControlsState) -> R) -> R {
        if let Some(ref app) = self.app_handle {
            if let Some(st) = app.try_state::<crate::media_controls::OSControlsState>() {
                return f(st.inner());
            }
        }
        f(&self.headless_os_controls)
    }

    pub fn server_handle_clone(&self) -> Option<crate::server::ServerHandle> {
        if let Some(ref app) = self.app_handle {
            if let Some(h) = app.try_state::<crate::server::ServerHandle>() {
                return Some(crate::server::ServerHandle {
                    token: h.token.clone(),
                    guest_token: Arc::clone(&h.guest_token),
                    port: h.port,
                    lan: h.lan,
                    events: h.events.clone(),
                });
            }
        }
        self.headless_server_handle.lock().ok().and_then(|g| {
            g.as_ref().map(|h| crate::server::ServerHandle {
                token: h.token.clone(),
                guest_token: Arc::clone(&h.guest_token),
                port: h.port,
                lan: h.lan,
                events: h.events.clone(),
            })
        })
    }

    pub(crate) fn with_room_ctx<'a, F, Fut, R>(
        &'a self,
        f: F,
    ) -> Pin<Box<dyn std::future::Future<Output = R> + Send + 'a>>
    where
        F: FnOnce(crate::room::RoomCtx<'a>) -> Fut + Send + 'a,
        Fut: std::future::Future<Output = R> + Send + 'a,
        R: 'a,
    {
        Box::pin(async move {
            if let Some(ref app) = self.app_handle {
                f(crate::room::RoomCtx::App(app)).await
            } else {
                f(crate::room::RoomCtx::Headless {
                    db: self.headless_db.as_deref(),
                    emit: Some(self.headless_emitter.as_ref()),
                })
                .await
            }
        })
    }
}

/// Verified caller metadata extracted strictly from `OMNI_CALLER_CTX` (never client body).
#[derive(Debug, Clone)]
pub(crate) struct CallerMeta {
    pub permission: String,
    pub room_caller_perm: Option<String>,
    pub is_guest: bool,
    pub is_desktop_ipc: bool,
    pub client_ip: String,
    pub paired_device_id: Option<String>,
    pub room_member_token: Option<String>,
    pub action_target_device_id: Option<String>,
}

pub(crate) fn caller_meta_and_sanitize(
    args: &mut JsonMap<String, Value>,
) -> Result<CallerMeta, NgcErrorInfo> {
    let ctx = current_caller_ctx();
    let (
        permission,
        is_guest,
        is_desktop_ipc,
        client_ip,
        paired_device_id,
        room_member_token,
        action_target_device_id,
    ) = match ctx {
        Some(c) => (
            c.permission,
            c.is_guest,
            c.is_desktop_ipc,
            c.client_ip.to_string(),
            c.paired_device_id,
            c.room_member_token,
            c.action_target_device_id,
        ),
        None => (
            "read".to_owned(),
            false,
            false,
            "127.0.0.1".to_owned(),
            None,
            None,
            None,
        ),
    };

    if !is_desktop_ipc {
        let body = Value::Object(args.clone());
        let caller = match current_caller_ctx() {
            Some(c) => c,
            None => crate::gap_gateway::OmniCallerCtx::paired(
                paired_device_id.as_deref().unwrap_or("unverified"),
                &permission,
                client_ip.parse().unwrap_or_else(|_| "127.0.0.1".parse().unwrap()),
            ),
        };
        if let Err(msg) = sanitize_json_args_c1_c2(&caller, false, body) {
            return Err(ngc_forbidden(msg.to_string()));
        }
    }

    // Strip any caller-supplied underscore spoofs unconditionally.
    args.retain(|k, _| !k.starts_with('_'));

    let room_caller_perm = if is_desktop_ipc {
        None
    } else {
        Some(permission.clone())
    };

    Ok(CallerMeta {
        permission,
        room_caller_perm,
        is_guest,
        is_desktop_ipc,
        client_ip,
        paired_device_id,
        room_member_token,
        action_target_device_id,
    })
}

pub(crate) fn ngc_invalid(msg: impl Into<String>) -> NgcErrorInfo {
    NgcErrorInfo::new(NgcErrorCode::InvalidArgument, msg.into())
}

pub(crate) fn ngc_forbidden(msg: impl Into<String>) -> NgcErrorInfo {
    NgcErrorInfo::new(NgcErrorCode::PermissionDenied, msg.into())
}

pub(crate) fn ngc_internal(msg: impl Into<String>) -> NgcErrorInfo {
    NgcErrorInfo::new(NgcErrorCode::Internal, msg.into())
}

pub(crate) fn ngc_from_domain_err(msg: String) -> NgcErrorInfo {
    let trimmed = msg.trim();
    let lower = trimmed.to_ascii_lowercase();
    if trimmed.starts_with("403:")
        || lower.contains("forbidden")
        || lower.contains("not a member of room")
        || lower.contains("not in room")
        || lower.contains("room member token")
    {
        NgcErrorInfo::new(NgcErrorCode::PermissionDenied, msg)
    } else if trimmed.starts_with("401:") || lower.contains("authentication required") {
        NgcErrorInfo::new(NgcErrorCode::Unauthenticated, msg)
    } else if trimmed.starts_with("429:") || lower.contains("rate limit") {
        NgcErrorInfo::new(NgcErrorCode::ResourceExhausted, msg)
    } else {
        NgcErrorInfo::new(NgcErrorCode::InvalidArgument, msg)
    }
}

pub(crate) fn strip_branch<'a>(op: &'a str, branch: &str) -> &'a str {
    let prefix = format!("{branch}.");
    op.strip_prefix(&prefix).unwrap_or(op)
}

fn normalize_prost_json_value(val: &mut Value) {
    match val {
        Value::Number(n) if !n.is_i64() && !n.is_u64() => {
            if let Some(f) = n.as_f64() {
                if f.is_finite()
                    && f.fract() == 0.0
                    && (-9_007_199_254_740_991.0..=9_007_199_254_740_991.0).contains(&f)
                {
                    *val = Value::Number(serde_json::Number::from(f as i64));
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                normalize_prost_json_value(item);
            }
        }
        Value::Object(map) => {
            for child in map.values_mut() {
                normalize_prost_json_value(child);
            }
        }
        _ => {}
    }
}

pub(crate) fn prost_struct_to_map(st: Option<&prost_types::Struct>) -> JsonMap<String, Value> {
    let mut map = st.map(prost_struct_to_json_map).unwrap_or_default();
    for val in map.values_mut() {
        normalize_prost_json_value(val);
    }
    map
}

pub(crate) fn map_to_prost_struct(map: &JsonMap<String, Value>) -> prost_types::Struct {
    json_map_to_prost_struct(map)
}

pub(crate) fn arg_val<'a>(args: &'a JsonMap<String, Value>, keys: &[&str]) -> Option<&'a Value> {
    for &k in keys {
        if let Some(v) = args.get(k) {
            if !v.is_null() {
                return Some(v);
            }
        }
    }
    None
}

pub(crate) fn arg_str(args: &JsonMap<String, Value>, keys: &[&str]) -> Option<String> {
    arg_val(args, keys).and_then(|v| match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    })
}

pub(crate) fn req_str(args: &JsonMap<String, Value>, keys: &[&str]) -> Result<String, NgcErrorInfo> {
    arg_str(args, keys).ok_or_else(|| {
        ngc_invalid(format!("missing required string argument: {}", keys.join(" / ")))
    })
}

pub(crate) fn arg_bool(args: &JsonMap<String, Value>, keys: &[&str]) -> Option<bool> {
    arg_val(args, keys).and_then(|v| match v {
        Value::Bool(b) => Some(*b),
        Value::String(s) if s.eq_ignore_ascii_case("true") => Some(true),
        Value::String(s) if s.eq_ignore_ascii_case("false") => Some(false),
        _ => None,
    })
}

pub(crate) fn req_bool(args: &JsonMap<String, Value>, keys: &[&str]) -> Result<bool, NgcErrorInfo> {
    arg_bool(args, keys).ok_or_else(|| {
        ngc_invalid(format!("missing required boolean argument: {}", keys.join(" / ")))
    })
}

pub(crate) fn arg_i64(args: &JsonMap<String, Value>, keys: &[&str]) -> Option<i64> {
    arg_val(args, keys).and_then(|v| {
        v.as_i64()
            .or_else(|| v.as_f64().map(|f| f as i64))
            .or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok()))
    })
}

pub(crate) fn arg_i32(args: &JsonMap<String, Value>, keys: &[&str]) -> Option<i32> {
    arg_i64(args, keys).and_then(|n| i32::try_from(n).ok())
}

pub(crate) fn arg_u32(args: &JsonMap<String, Value>, keys: &[&str]) -> Option<u32> {
    arg_i64(args, keys).and_then(|n| u32::try_from(n).ok())
}

pub(crate) fn arg_u64(args: &JsonMap<String, Value>, keys: &[&str]) -> Option<u64> {
    arg_i64(args, keys).and_then(|n| u64::try_from(n).ok())
}

pub(crate) fn arg_usize(args: &JsonMap<String, Value>, keys: &[&str]) -> Option<usize> {
    arg_i64(args, keys).and_then(|n| usize::try_from(n).ok())
}

pub(crate) fn arg_f64(args: &JsonMap<String, Value>, keys: &[&str]) -> Option<f64> {
    arg_val(args, keys).and_then(|v| {
        v.as_f64()
            .or_else(|| v.as_i64().map(|i| i as f64))
            .or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))
    })
}

pub(crate) fn req_f64(args: &JsonMap<String, Value>, keys: &[&str]) -> Result<f64, NgcErrorInfo> {
    arg_f64(args, keys).ok_or_else(|| {
        ngc_invalid(format!("missing required numeric argument: {}", keys.join(" / ")))
    })
}

pub(crate) fn arg_string_vec(args: &JsonMap<String, Value>, keys: &[&str]) -> Option<Vec<String>> {
    arg_val(args, keys).and_then(|v| match v {
        Value::Array(arr) => Some(
            arr.iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect(),
        ),
        Value::String(s) => Some(vec![s.clone()]),
        _ => None,
    })
}

pub(crate) fn arg_f32_vec(args: &JsonMap<String, Value>, keys: &[&str]) -> Option<Vec<f32>> {
    arg_val(args, keys).and_then(|v| match v {
        Value::Array(arr) => Some(
            arr.iter()
                .filter_map(|item| item.as_f64().map(|f| f as f32))
                .collect(),
        ),
        Value::String(s) => Some(
            s.split(',')
                .filter_map(|part| part.trim().parse::<f32>().ok())
                .collect(),
        ),
        _ => None,
    })
}

pub(crate) fn selection_has_field(selection: Option<&ProtoSelection>, name: &str) -> bool {
    fn visit_fields(fields: &[ProtoSelectionField], target: &str) -> bool {
        for f in fields {
            if f.name == target {
                return true;
            }
            if let Some(ref child) = f.children {
                if visit_fields(&child.fields, target) {
                    return true;
                }
            }
        }
        false
    }
    selection.is_some_and(|sel| visit_fields(&sel.fields, name))
}

fn value_to_prost_struct(val: Value) -> NgcResult<prost_types::Struct> {
    match val {
        Value::Object(map) => Ok(map_to_prost_struct(&map)),
        other => {
            let mut m = JsonMap::new();
            m.insert("value".to_owned(), other);
            Ok(map_to_prost_struct(&m))
        }
    }
}

pub(crate) fn ok_object_stream(rows: Vec<Value>) -> NgcResult<BoxStream<QueryResponse>> {
    let mut structs = Vec::with_capacity(rows.len());
    for row in rows {
        structs.push(value_to_prost_struct(row)?);
    }
    let count = structs.len() as u64;
    let items = vec![
        Ok(QueryResponse {
            chunk: Some(query_response::Chunk::Rows(RowSetChunk {
                foreach_index: 0,
                rows: structs,
                last_for_index: true,
                error: None,
            })),
        }),
        Ok(QueryResponse {
            chunk: Some(query_response::Chunk::Complete(Complete {
                next_cursor: String::new(),
                truncated: false,
                rows_total: count,
                upstream_calls: 1,
                latency_us: 0,
            })),
        }),
    ];
    Ok(Box::pin(stream::iter(items)))
}

pub(crate) fn ok_single_object_stream(obj: Option<Value>) -> NgcResult<BoxStream<QueryResponse>> {
    match obj {
        Some(v) => ok_object_stream(vec![v]),
        None => ok_object_stream(Vec::new()),
    }
}

pub(crate) fn ok_scalar_stream(val: Value) -> NgcResult<BoxStream<QueryResponse>> {
    if val.is_null() {
        return ok_object_stream(Vec::new());
    }
    let mut m = JsonMap::new();
    m.insert("value".to_owned(), val);
    ok_object_stream(vec![Value::Object(m)])
}

pub(crate) fn ok_scalar_list_stream(values: Vec<Value>) -> NgcResult<BoxStream<QueryResponse>> {
    let rows = values
        .into_iter()
        .map(|v| {
            let mut m = JsonMap::new();
            m.insert("value".to_owned(), v);
            Value::Object(m)
        })
        .collect();
    ok_object_stream(rows)
}

#[allow(dead_code)]
pub(crate) fn ok_json_scalar_stream(op_name: &str, val: Value) -> NgcResult<BoxStream<QueryResponse>> {
    let mut m = JsonMap::new();
    m.insert(op_name.to_owned(), val);
    ok_object_stream(vec![Value::Object(m)])
}

pub(crate) fn now_unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Maps `OmniRuntimeHandles::events_tx` broadcasts into a cancellation-safe NGC `Event` stream.
pub(crate) fn broadcast_events_stream<F>(
    rx: broadcast::Receiver<(String, Value)>,
    cancel: tokio_util::sync::CancellationToken,
    mapper: F,
) -> BoxStream<gap_proto::ngc::v1::Event>
where
    F: FnMut(&str, Value) -> Option<Value> + Send + 'static,
{
    let s = stream::unfold(
        (rx, cancel, mapper, 0u64),
        |(mut rx, cancel, mut mapper, mut seq)| async move {
            loop {
                let recv_res = tokio::select! {
                    biased;
                    () = cancel.cancelled() => return None,
                    res = rx.recv() => res,
                };
                match recv_res {
                    Ok((ev_name, payload)) => {
                        if let Some(obj_val) = mapper(&ev_name, payload) {
                            seq = seq.saturating_add(1);
                            let now = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .unwrap_or_default();
                            let st = match obj_val {
                                Value::Object(map) => map_to_prost_struct(&map),
                                other => {
                                    let mut map = JsonMap::new();
                                    map.insert("value".to_owned(), other);
                                    map_to_prost_struct(&map)
                                }
                            };
                            let ev_id = format!("{ev_name}:{seq}");
                            let event = gap_proto::ngc::v1::Event {
                                id: ev_id.clone(),
                                at: Some(prost_types::Timestamp {
                                    seconds: now.as_secs() as i64,
                                    nanos: now.subsec_nanos() as i32,
                                }),
                                payload: Some(st),
                                resume_token: ev_id,
                            };
                            return Some((Ok(event), (rx, cancel, mapper, seq)));
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => return None,
                }
            }
        },
    );
    Box::pin(s)
}

pub(crate) fn ok_foreach_stream(chunks: Vec<(u32, Vec<Value>)>) -> NgcResult<BoxStream<QueryResponse>> {
    let mut items = Vec::with_capacity(chunks.len() + 1);
    let mut total = 0u64;
    for (idx, rows) in chunks {
        total += rows.len() as u64;
        let mut structs = Vec::with_capacity(rows.len());
        for row in rows {
            structs.push(value_to_prost_struct(row)?);
        }
        items.push(Ok(QueryResponse {
            chunk: Some(query_response::Chunk::Rows(RowSetChunk {
                foreach_index: idx,
                rows: structs,
                last_for_index: true,
                error: None,
            })),
        }));
    }
    items.push(Ok(QueryResponse {
        chunk: Some(query_response::Chunk::Complete(Complete {
            next_cursor: String::new(),
            truncated: false,
            rows_total: total,
            upstream_calls: 1,
            latency_us: 0,
        })),
    }));
    Ok(Box::pin(stream::iter(items)))
}

pub(crate) fn mutate_ok(val: Value, comp_token: impl Into<String>) -> NgcResult<MutateResponse> {
    let st = match val {
        Value::Object(map) => map_to_prost_struct(&map),
        other => {
            let mut map = JsonMap::new();
            map.insert("value".to_owned(), other);
            map_to_prost_struct(&map)
        }
    };
    Ok(MutateResponse {
        outcome: MutationOutcome::OutcomeApplied as i32,
        result: Some(st),
        error: None,
        compensation_token: comp_token.into(),
        was_replayed: false,
        dry_run_report: None,
    })
}

pub(crate) fn mutate_dry_run_ok(preview: Value) -> NgcResult<MutateResponse> {
    let st = match preview {
        Value::Object(map) => map_to_prost_struct(&map),
        other => {
            let mut map = JsonMap::new();
            map.insert("value".to_owned(), other);
            map_to_prost_struct(&map)
        }
    };
    Ok(MutateResponse {
        outcome: MutationOutcome::OutcomeDryRun as i32,
        result: Some(st.clone()),
        error: None,
        compensation_token: String::new(),
        was_replayed: false,
        dry_run_report: Some(st),
    })
}

pub(crate) fn default_limits() -> Limits {
    Limits {
        max_batch_size: 200,
        max_in_flight: 16,
        max_page_size: 200,
        default_timeout_ms: 30_000,
        max_response_bytes: 8 * 1024 * 1024,
    }
}

pub(crate) fn ex(intent: &str, gapql: &str) -> Example {
    Example {
        intent: intent.to_owned(),
        gapql: gapql.to_owned(),
        negative: false,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn op_desc(
    name: &str,
    kind: ProtoOpKind,
    side_effect: SideEffectHint,
    description: &str,
    examples: Vec<Example>,
    compensate: &str,
    supports_dry_run: bool,
    key_fields: Vec<&str>,
) -> OperationDescriptor {
    OperationDescriptor {
        name: name.to_owned(),
        kind: kind as i32,
        description: description.to_owned(),
        input_schema: None,
        output_schema: None,
        side_effect_hint: side_effect as i32,
        idempotent_hint: kind == ProtoOpKind::Query,
        supports_dry_run,
        compensation_operation: compensate.to_owned(),
        examples,
        cost_weight: 1,
        pagination: 0,
        key_fields: key_fields.into_iter().map(str::to_owned).collect(),
        annotations: HashMap::new(),
    }
}

pub(crate) fn with_op_annotations(
    mut desc: OperationDescriptor,
    extra: &[(&str, &str)],
) -> OperationDescriptor {
    for (k, v) in extra {
        desc.annotations.insert((*k).to_owned(), (*v).to_owned());
    }
    desc
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn describe_ok(
    connector_id: &str,
    protocol: Protocol,
    spec_hash: &str,
    schema_sdl: &str,
    operations: Vec<OperationDescriptor>,
    node_categories: Vec<&str>,
    synopsis_hint: &str,
    foreach_batch: bool,
    tasks: bool,
) -> NgcResult<DescribeResponse> {
    describe_ok_with_subs(
        connector_id,
        protocol,
        spec_hash,
        schema_sdl,
        operations,
        node_categories,
        synopsis_hint,
        foreach_batch,
        tasks,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn describe_ok_with_subs(
    connector_id: &str,
    protocol: Protocol,
    spec_hash: &str,
    schema_sdl: &str,
    operations: Vec<OperationDescriptor>,
    node_categories: Vec<&str>,
    synopsis_hint: &str,
    foreach_batch: bool,
    tasks: bool,
    subscriptions: bool,
) -> NgcResult<DescribeResponse> {
    let caps = Capabilities {
        foreach_batch,
        tasks,
        dry_run: true,
        idempotency: true,
        subscribe: subscriptions,
        ..Capabilities::default()
    };
    let injected_sdl = inject_compensate_directives(schema_sdl, &operations);
    Ok(DescribeResponse {
        not_modified: false,
        description: Some(ConnectorDescription {
            connector_id: connector_id.to_owned(),
            connector_version: env!("CARGO_PKG_VERSION").to_owned(),
            ngc_version: "gap/0.1".to_owned(),
            protocol: protocol as i32,
            spec_hash: spec_hash.to_owned(),
            capabilities: Some(caps),
            limits: Some(default_limits()),
            schema_sdl: injected_sdl,
            operations,
            meta: Some(MetaSummary {
                node_categories: node_categories.into_iter().map(str::to_owned).collect(),
                edge_predicates: Vec::new(),
                synopsis_hint: synopsis_hint.to_owned(),
            }),
            auth: None,
        }),
    })
}

/// Injects GAP `@compensate(with: "...")` directives onto `type Mutation` fields whose
/// `OperationDescriptor` declares a `compensation_operation` (`RUN-070`), so `EmbeddedGateway`
/// (`LocalIpc` / `OfflineLanPqc`) executes reversible mutations without needing duplicate manual
/// SDL annotations.
pub(crate) fn inject_compensate_directives(schema_sdl: &str, operations: &[OperationDescriptor]) -> String {
    let comp_map: std::collections::HashMap<&str, &str> = operations
        .iter()
        .filter(|op| {
            op.kind == gap_proto::ngc::v1::OpKind::Mutation as i32
                && !op.compensation_operation.trim().is_empty()
        })
        .map(|op| (op.name.as_str(), op.compensation_operation.trim()))
        .collect();
    if comp_map.is_empty() {
        return schema_sdl.to_owned();
    }
    let Ok(mut doc) = apollo_compiler::ast::Document::parse(schema_sdl, "connector.graphql") else {
        return schema_sdl.to_owned();
    };
    let mut changed = false;
    for def in &mut doc.definitions {
        if let apollo_compiler::ast::Definition::ObjectTypeDefinition(obj) = def {
            if obj.name.as_str() == "Mutation" {
                let obj_mut = apollo_compiler::Node::make_mut(obj);
                for field in &mut obj_mut.fields {
                    let Some(&comp) = comp_map.get(field.name.as_str()) else {
                        continue;
                    };
                    if field
                        .directives
                        .iter()
                        .any(|d| d.name.as_str() == "compensate")
                    {
                        continue;
                    }
                    let field_mut = apollo_compiler::Node::make_mut(field);
                    field_mut.directives.0.push(apollo_compiler::Node::new(
                        apollo_compiler::ast::Directive {
                            name: apollo_compiler::Name::new_unchecked("compensate"),
                            arguments: vec![apollo_compiler::Node::new(
                                apollo_compiler::ast::Argument {
                                    name: apollo_compiler::Name::new_unchecked("with"),
                                    value: apollo_compiler::Node::new(
                                        apollo_compiler::ast::Value::String(comp.to_owned()),
                                    ),
                                },
                            )],
                        },
                    ));
                    changed = true;
                }
            }
        }
    }
    if changed {
        doc.to_string()
    } else {
        schema_sdl.to_owned()
    }
}

/// Registers all 7 Omni Music domain connectors + 2 cross-branch joins on `engine`.
pub async fn register_omni_music_branches(
    engine: &OmniGapEngine,
    handles: Arc<OmniRuntimeHandles>,
) -> GapResult<u64> {
    if let Ok(tasks) = engine.task_engine() {
        handles.set_gateway_handles(Arc::clone(&engine.stores().context), tasks);
    }

    let library_conn = Arc::new(library::LibraryConnector::new(Arc::clone(&handles)));
    let audio_conn = Arc::new(audio::AudioConnector::new(Arc::clone(&handles)));
    let sync_conn = Arc::new(sync::SyncConnector::new(Arc::clone(&handles)));
    let rooms_conn = Arc::new(rooms::RoomsConnector::new(Arc::clone(&handles)));
    let media_conn = Arc::new(media::MediaConnector::new(Arc::clone(&handles)));
    let librarian_conn = Arc::new(librarian::LibrarianConnector::new(Arc::clone(&handles)));
    let system_conn = Arc::new(system::SystemConnector::new(Arc::clone(&handles)));

    let lib_comp = library::compensation_map();

    let reg_library = BranchRegistration::from_in_process_connector(
        BranchId::new("library")?,
        TrustTier::T0,
        SnapshotProtocol::Sql,
        library_conn,
        lib_comp,
    )
    .await?;

    let reg_audio = BranchRegistration::from_in_process_connector(
        BranchId::new("audio")?,
        TrustTier::T0,
        SnapshotProtocol::Custom,
        audio_conn,
        audio::compensation_map(),
    )
    .await?;

    let reg_sync = BranchRegistration::from_in_process_connector(
        BranchId::new("sync")?,
        TrustTier::T0,
        SnapshotProtocol::Custom,
        sync_conn,
        BTreeMap::new(),
    )
    .await?;

    let reg_rooms = BranchRegistration::from_in_process_connector(
        BranchId::new("rooms")?,
        TrustTier::T0,
        SnapshotProtocol::Custom,
        rooms_conn,
        rooms::compensation_map(),
    )
    .await?;

    let media_weak = Arc::downgrade(&media_conn);
    let cancel_hook: MediaCancelHook = Arc::new(move |task_id| {
        if let Some(mc) = media_weak.upgrade() {
            mc.cancel_local_download(task_id);
        }
    });
    handles.set_media_cancel_hook(Arc::clone(&cancel_hook));
    engine.set_media_cancel_hook(Some(cancel_hook));

    let reg_media = BranchRegistration::from_in_process_connector(
        BranchId::new("media")?,
        TrustTier::T2,
        SnapshotProtocol::Custom,
        media_conn,
        BTreeMap::new(),
    )
    .await?;

    let reg_librarian = BranchRegistration::from_in_process_connector(
        BranchId::new("librarian")?,
        TrustTier::T0,
        SnapshotProtocol::Custom,
        librarian_conn,
        librarian::compensation_map(),
    )
    .await?;

    let reg_system = BranchRegistration::from_in_process_connector(
        BranchId::new("system")?,
        TrustTier::T0,
        SnapshotProtocol::Custom,
        system_conn,
        system::compensation_map(),
    )
    .await?;

    let join_room_track = JoinEdge {
        id: "join-room-playback-track".to_owned(),
        source_branch: reg_rooms.input.uid,
        source_type: "rooms_RoomPlayback".to_owned(),
        field_name: "track".to_owned(),
        target_operation: OperationId::new("library.getTracks")?,
        keys: vec![JoinKeyPair {
            source_field: "trackId".to_owned(),
            target_argument: "id".to_owned(),
        }],
        cardinality: JoinCardinality::OneToOne,
        strategy: JoinStrategy::ForeachBatch,
        allow_per_key_fallback: false,
        max_depth: None,
        status: JoinStatus::Active,
    };

    let join_track_memories = JoinEdge {
        id: "join-track-memories".to_owned(),
        source_branch: reg_library.input.uid,
        source_type: "library_Track".to_owned(),
        field_name: "memories".to_owned(),
        target_operation: OperationId::new("librarian.getAgentMemories")?,
        keys: vec![JoinKeyPair {
            source_field: "id".to_owned(),
            target_argument: "trackId".to_owned(),
        }],
        cardinality: JoinCardinality::OneToMany,
        strategy: JoinStrategy::ForeachBatch,
        allow_per_key_fallback: false,
        max_depth: None,
        status: JoinStatus::Active,
    };

    engine.register_and_publish(
        vec![
            reg_library,
            reg_audio,
            reg_sync,
            reg_rooms,
            reg_media,
            reg_librarian,
            reg_system,
        ],
        vec![join_room_track, join_track_memories],
    )
}

impl OmniGapEngine {
    /// Builds a complete 7-branch Omni Music GAP gateway engine with all 139 operations,
    /// cross-branch `@join` edges, and multilingual EN/VI/ZH discovery index.
    pub async fn build_omni_music_engine(
        stores: OmniGapStores,
        clock: Arc<dyn Clock>,
        handles: Arc<OmniRuntimeHandles>,
    ) -> GapResult<Self> {
        let engine = Self::new(stores, clock)?;
        engine.set_runtime_handles(Arc::downgrade(&handles));
        register_omni_music_branches(&engine, handles).await?;
        engine.attach_configured_embeddings().await;
        Ok(engine)
    }

    /// Builds a complete 7-branch [`OmniGapEngine`] wrapped in `Arc` and wires its weak reference
    /// onto [`OmniRuntimeHandles::gap_engine`] cleanly without reference cycles.
    pub async fn build_omni_music_engine_arc(
        stores: OmniGapStores,
        clock: Arc<dyn Clock>,
        handles: Arc<OmniRuntimeHandles>,
    ) -> GapResult<Arc<Self>> {
        let engine = Arc::new(Self::build_omni_music_engine(stores, clock, Arc::clone(&handles)).await?);
        handles.set_gap_engine(Arc::downgrade(&engine));
        Ok(engine)
    }
}
