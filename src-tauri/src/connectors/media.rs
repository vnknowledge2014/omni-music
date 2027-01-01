//! `media` GAP Connector (`TrustTier::T2`, spotlighted, 14 operations including `downloadProgress` subscription).
//!
//! All T2 external/network operations are spotlighted cleanly through GAP policy (`omni_music.cedar`
//! Rule 3 + Rule 11). `downloadYoutube` integrates with durable `TaskEngine` / `SqliteTaskStore`
//! (`tasks.db`) and pushes progress events via SSE (`download_progress`, `agent-download-finished`,
//! `gap_task_progress`) alongside native NGC task lifecycle (`start_task`, `get_task`,
//! `cancel_task`, `watch_task`).

use std::collections::BTreeMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use futures_util::stream;
use gap_core::clock::{Clock, SystemClock};
use gap_core::ids::TaskId;
use gap_core::snapshot::TrustTier;
use gap_exec::tasks::{
    TaskStrategy, TaskStepKind, TaskStepSnapshot, TaskStepSpec, TaskStatePayload,
};
use gap_ngc_sdk::connector::{BoxStream, CallScope, Connector, NgcResult};
use gap_proto::ngc::v1::{
    CancelTaskRequest, DescribeRequest, DescribeResponse, Event, GetTaskRequest, MutateRequest,
    MutateResponse, OpKind as ProtoOpKind, Protocol, QueryRequest, QueryResponse, SideEffectHint,
    StartTaskRequest, SubscribeRequest, TaskState as ProtoTaskState, TaskStatus as ProtoTaskStatus,
    WatchTaskRequest,
};
use gap_store::tasks::{TaskEventRecord, TaskRecord, TaskStatus as StoreTaskStatus, TaskTransitionRequest};
use serde_json::{Value, json};
use tauri::Manager;
use tokio::sync::broadcast;

use crate::connectors::{
    CallerMeta, OmniRuntimeHandles, arg_bool, arg_f64, arg_str, arg_u32, arg_val,
    broadcast_events_stream, caller_meta_and_sanitize, describe_ok_with_subs, ex, mutate_dry_run_ok,
    mutate_ok, ngc_forbidden, ngc_from_domain_err, ngc_internal, ngc_invalid, now_unix_ms,
    ok_object_stream, ok_single_object_stream, op_desc, prost_struct_to_map, req_str, strip_branch,
};
use crate::gap_gateway::omni_tenant_id;

const SDL: &str = r#"
type YouTubeSearchResult {
    id: ID!
    title: String!
    url: String!
    channel: String!
    duration_string: String!
    thumbnail_url: String!
    view_count: Int!
    item_kind: String
}

type StreamTrack {
    video_id: ID!
    title: String!
    artist: String!
    duration: Int!
    thumbnail_url: String!
}

type YouTubeMixTrack {
    id: ID!
    title: String!
    artist: String!
    album: String!
    duration: Int!
    cover_url: String!
    file_path: String!
    is_favorite: Boolean!
    play_count: Int!
    genre: String
    source_type: String!
    video_id: String
    year: Int
}

type LyricsCandidate {
    id: Int!
    trackName: String!
    artistName: String!
    albumName: String!
    duration: Float!
    hasSynced: Boolean!
    hasPlain: Boolean!
}

type LyricsResult {
    id: Int
    name: String
    trackName: String
    artistName: String
    albumName: String
    duration: Float
    instrumental: Boolean
    syncedLyrics: String
    plainLyrics: String
    source: String
    matcherVersion: Int
    candidates: [LyricsCandidate!]
}

type WebSearchResult {
    query: String!
    results: [String!]!
}

type ImageSearchResult {
    query: String!
    urls: [String!]!
}

type HeadphoneEqResult {
    found: Boolean!
    headphone: String
    gains: [Float!]!
}

type InsertStreamTrackResult {
    id: ID!
    video_id: ID!
}

type MediaDownloadResult {
    taskId: ID!
    message: String!
}

type AlignLyricsResult {
    lrc: String!
}

type PrefetchStreamResult {
    ok: Boolean!
    videoId: ID!
}

input StreamTrackInput {
    video_id: ID
    videoId: ID
    title: String
    artist: String
    duration: Int
    thumbnail_url: String
    thumbnailUrl: String
}

type MediaEventPayload {
    phase: String
    percent: Float
    title: String
    error: String
    url: String
    successCount: Int
    successTracks: [String!]
    errors: [String!]
    targetPlaylist: String
    agentSessionId: ID
    taskId: ID
    event: String
    detail: String
    video_id: ID
    stream_video_id: ID
    local_track_id: ID
    local_file_path: String
    offset_seconds: Float
}

type MediaEvent {
    event: String!
    phase: String
    percent: Float
    title: String
    error: String
    taskId: ID
    payload: MediaEventPayload!
    payload_json: String!
    timestamp_ms: Float!
}

type Query {
    searchYoutube(query: String!, limit: Int): [YouTubeSearchResult!]!
    streamYoutubeSearch(query: String!, limit: Int): [StreamTrack!]!
    youtubeMix(videoId: ID, video_id: ID, mixId: ID, mix_id: ID, url: String, limit: Int): [YouTubeMixTrack!]!
    youtubePlaylist(playlistId: ID, playlist_id: ID, url: String, limit: Int): [YouTubeMixTrack!]!
    fetchLyrics(
        title: String!,
        artist: String!,
        duration: Float,
        trackId: ID,
        track_id: ID,
        filePath: String,
        file_path: String,
        forceRefresh: Boolean,
        force_refresh: Boolean,
        lrclibId: Int,
        lrclib_id: Int,
        searchQuery: String,
        search_query: String,
        includeWebFallback: Boolean,
        include_web_fallback: Boolean
    ): LyricsResult
    webSearch(query: String!): WebSearchResult!
    imageSearch(query: String!): ImageSearchResult!
    searchHeadphoneEq(query: String!): HeadphoneEqResult!
}

type Mutation {
    insertStreamTrack(
        track: StreamTrackInput,
        videoId: ID,
        video_id: ID,
        title: String,
        artist: String,
        duration: Int,
        thumbnailUrl: String,
        thumbnail_url: String
    ): InsertStreamTrackResult!

    downloadYoutube(
        url: String!,
        agentModel: String,
        agent_model: String,
        apiKey: String,
        api_key: String,
        apiBaseUrl: String,
        api_base_url: String,
        isPlaylist: Boolean,
        is_playlist: Boolean,
        playlistLimit: Int,
        playlist_limit: Int,
        targetPlaylist: String,
        target_playlist: String,
        audioQuality: String,
        audio_quality: String,
        autoFixMetadata: Boolean,
        auto_fix_metadata: Boolean
    ): MediaDownloadResult!

    convertStreamToDownload(
        trackId: ID,
        track_id: ID,
        agentModel: String,
        agent_model: String,
        apiKey: String,
        api_key: String,
        apiBaseUrl: String,
        api_base_url: String
    ): MediaDownloadResult!

    alignLyricsWithAi(
        audioPath: String,
        audio_path: String,
        plainLyrics: String,
        plain_lyrics: String,
        mode: String,
        language: String
    ): AlignLyricsResult!

    prefetchStream(
        videoId: ID,
        video_id: ID
    ): PrefetchStreamResult!
}

type Subscription {
    downloadProgress: MediaEvent!
}
"#;

#[derive(Clone)]
struct TrackedDownloadTask {
    status: ProtoTaskStatus,
    canceled: Arc<AtomicBool>,
    abort_handle: Option<tokio::task::AbortHandle>,
    tx: broadcast::Sender<ProtoTaskStatus>,
}

pub struct MediaConnector {
    handles: Arc<OmniRuntimeHandles>,
    tasks: Arc<RwLock<BTreeMap<String, TrackedDownloadTask>>>,
}

pub(crate) fn normalize_image_search_query(raw: &str) -> String {
    const NOISE_TOKENS: &[&str] = &[
        "artist", "official", "portrait", "photo", "picture", "image", "images", "wallpaper",
        "cover", "artwork", "album", "playlist", "high", "quality", "hd", "4k", "ảnh", "anh",
        "bìa", "bia", "hình", "hinh", "chân", "chan", "dung", "chất", "chat", "lượng", "luong",
        "cao", "đẹp", "dep", "phù", "phu", "hợp", "hop", "với", "voi", "của", "cua", "cho",
        "tìm", "tim", "nghệ", "nghe", "sĩ", "si", "ca",
    ];
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let kept: Vec<&str> = trimmed
        .split_whitespace()
        .filter(|tok| {
            let clean = tok
                .trim_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '\'')
                .to_lowercase();
            !clean.is_empty() && !NOISE_TOKENS.contains(&clean.as_str())
        })
        .collect();
    if kept.is_empty() {
        trimmed.to_owned()
    } else {
        kept.join(" ")
    }
}

pub(crate) fn parse_itunes_artwork_urls(json_val: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(arr) = json_val.get("results").and_then(Value::as_array) {
        for item in arr {
            if let Some(art) = item.get("artworkUrl100").and_then(Value::as_str) {
                let upgraded = art.replace("100x100bb", "600x600bb");
                if upgraded.starts_with("https://") {
                    out.push(upgraded);
                }
            }
        }
    }
    out
}

pub(crate) fn parse_wikipedia_pageimage_urls(json_val: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let Some(pages) = json_val
        .get("query")
        .and_then(|q| q.get("pages"))
        .and_then(Value::as_object)
    else {
        return out;
    };
    let mut keys: Vec<&String> = pages.keys().collect();
    keys.sort();
    for k in keys {
        let Some(page) = pages.get(k) else {
            continue;
        };
        let src = page
            .get("original")
            .and_then(|o| o.get("source"))
            .and_then(Value::as_str)
            .or_else(|| {
                page.get("thumbnail")
                    .and_then(|t| t.get("source"))
                    .and_then(Value::as_str)
            });
        if let Some(url) = src {
            let lower = url.to_ascii_lowercase();
            let path_part = lower.split('?').next().unwrap_or(&lower);
            let is_raster = path_part.ends_with(".jpg")
                || path_part.ends_with(".jpeg")
                || path_part.ends_with(".png")
                || path_part.ends_with(".webp");
            if url.starts_with("https://") && is_raster {
                out.push(url.to_owned());
            }
        }
    }
    out
}

pub(crate) fn filter_valid_image_urls(urls: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for raw in urls {
        let trimmed = raw.trim();
        if trimmed.starts_with("https://")
            && crate::downloader::validate_fetch_url(trimmed).is_ok()
            && seen.insert(trimmed.to_owned())
        {
            out.push(trimmed.to_owned());
        }
    }
    out
}

impl MediaConnector {
    #[must_use]
    pub fn new(handles: Arc<OmniRuntimeHandles>) -> Self {
        Self {
            handles,
            tasks: Arc::new(RwLock::new(BTreeMap::new())),
        }
    }

    fn require_desktop(meta: &CallerMeta, op: &str) -> Result<(), gap_core::error::NgcErrorInfo> {
        if meta.is_desktop_ipc {
            Ok(())
        } else {
            Err(ngc_forbidden(format!(
                "`media.{op}` is restricted to host:desktop callers"
            )))
        }
    }

    #[cfg(test)]
    pub(crate) fn insert_test_task(&self, url: &str) -> TaskId {
        let task_uuid = TaskId::new_v7();
        let task_id_str = task_uuid.to_string();
        let (tx, _) = broadcast::channel::<ProtoTaskStatus>(32);
        let canceled = Arc::new(AtomicBool::new(false));
        let initial_status = ProtoTaskStatus {
            task_id: task_id_str.clone(),
            state: ProtoTaskState::Working as i32,
            message: format!("Downloading {url}"),
            artifacts: Vec::new(),
            input_request: String::new(),
            updated_at: None,
            seq: 1,
            error: None,
        };
        if let Ok(mut map) = self.tasks.write() {
            map.insert(
                task_id_str,
                TrackedDownloadTask {
                    status: initial_status,
                    canceled,
                    abort_handle: None,
                    tx,
                },
            );
        }
        self.persist_initial_gap_task(task_uuid, url);
        task_uuid
    }

    #[cfg(test)]
    pub(crate) fn push_test_progress(&self, task_id: &str, message: &str) {
        if let Ok(mut map) = self.tasks.write() {
            if let Some(entry) = map.get_mut(task_id) {
                entry.status.seq += 1;
                entry.status.message = message.to_owned();
                let _ = entry.tx.send(entry.status.clone());
            }
        }
    }

    /// Cancels a live download task (`task_id`), or all active download tasks when `task_id` is empty.
    pub fn cancel_local_download(&self, task_id: &str) {
        if let Ok(mut map) = self.tasks.write() {
            let keys: Vec<String> = if task_id.is_empty() {
                map.keys().cloned().collect()
            } else {
                vec![task_id.to_owned()]
            };
            for key in keys {
                if let Some(entry) = map.get_mut(&key) {
                    entry.canceled.store(true, Ordering::Relaxed);
                    if let Some(abort_handle) = entry.abort_handle.take() {
                        abort_handle.abort();
                    }
                    entry.status.state = ProtoTaskState::Canceled as i32;
                    entry.status.message = "Canceled".to_owned();
                    entry.status.seq += 1;
                    let _ = entry.tx.send(entry.status.clone());
                }
            }
        }
    }

    fn resolve_model_and_base(&self, model: &str, base_opt: Option<String>) -> (String, String) {
        if let Some(ref app) = self.handles.app_handle {
            let m = crate::app_settings::resolve_model(app, model);
            let b = crate::app_settings::resolve_base_url_opt(app, base_opt);
            (m, b)
        } else {
            let dir = self.handles.app_data_dir();
            let m = crate::app_settings::resolve_model_in_dir(&dir, model);
            let b = crate::app_settings::resolve_base_url_in_dir(
                &dir,
                base_opt.as_deref().unwrap_or(""),
            );
            (m, b)
        }
    }

    fn parse_stream_track(
        args: &serde_json::Map<String, Value>,
    ) -> Result<crate::streamer::StreamTrack, gap_core::error::NgcErrorInfo> {
        let map = if let Some(track_val) = arg_val(args, &["track"]) {
            if let Ok(exact) = serde_json::from_value::<crate::streamer::StreamTrack>(track_val.clone()) {
                return Ok(exact);
            }
            track_val
                .as_object()
                .ok_or_else(|| ngc_invalid("invalid StreamTrack object: expected object"))?
        } else {
            args
        };
        let video_id = req_str(map, &["video_id", "videoId"])?;
        let title = arg_str(map, &["title"]).unwrap_or_else(|| video_id.clone());
        let artist = arg_str(map, &["artist"]).unwrap_or_else(|| "Unknown Artist".to_owned());
        let duration = arg_u32(map, &["duration"]).unwrap_or(0);
        let thumbnail_url = arg_str(map, &["thumbnail_url", "thumbnailUrl"]).unwrap_or_default();
        Ok(crate::streamer::StreamTrack {
            video_id,
            title,
            artist,
            duration,
            thumbnail_url,
        })
    }

    fn persist_initial_gap_task(&self, task_id: TaskId, url: &str) {
        let Some(te) = self.handles.task_engine() else {
            return;
        };
        let now = SystemClock.now_timestamp();
        let tenant = gap_core::ids::TenantScope::new(omni_tenant_id());
        let step_spec = TaskStepSpec {
            id: "download_youtube".to_owned(),
            depends_on: Vec::new(),
            kind: TaskStepKind::Delegate {
                branch: "media".to_owned(),
                operation: "downloadYoutube".to_owned(),
                message: json!({ "url": url }),
                expect_artifacts: Vec::new(),
            },
            bindings: Vec::new(),
            compensate_operation: None,
            resumable: false,
            idempotency_key: None,
            connector_replay_safe: false,
        };
        let payload = TaskStatePayload {
            context_id: None,
            goal: Some(format!("Download media from {url}")),
            strategy: TaskStrategy::Single,
            saga: false,
            principal_id: "desktop".to_owned(),
            principal: None,
            idempotency_key: None,
            hop_count: 0,
            trace_path: vec!["media".to_owned()],
            spec_steps: vec![step_spec],
            steps: vec![TaskStepSnapshot {
                id: "download_youtube".to_owned(),
                state: StoreTaskStatus::Working,
                result: None,
                error: None,
                remote_task_id: None,
                skipped_on_missing: false,
                runtime_record: None,
            }],
            completed_step_order: Vec::new(),
            artifacts: Vec::new(),
            pending_approval: None,
            pending_approval_step_id: None,
            pending_approval_detail: None,
            approval_record: None,
            created_at: now,
            deadline_at: None,
            error: None,
            last_seq: 1,
        };
        let payload_json = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_owned());
        let rec = TaskRecord {
            task_id,
            status: StoreTaskStatus::Submitted,
            payload_json: payload_json.clone(),
            lease_owner: Some("media-connector".to_owned()),
            lease_expires_at: None,
            updated_at: now,
        };
        let ev = TaskEventRecord {
            task_id,
            seq: 1,
            status: StoreTaskStatus::Submitted,
            payload_json: json!({ "phase": "submitted", "url": url }).to_string(),
            emitted_at: now,
        };
        if te.store().put_task(&tenant, &rec, &ev).is_ok() {
            let _ = te.store().transition_task(
                &tenant,
                &TaskTransitionRequest {
                    task_id,
                    to_status: StoreTaskStatus::Working,
                    payload_json: Some(payload_json),
                    lease_owner: Some(Some("media-connector".to_owned())),
                    lease_expires_at: None,
                    event_payload_json: json!({ "phase": "working", "url": url }).to_string(),
                    now,
                },
            );
        }
    }

    fn transition_gap_task(
        handles: &OmniRuntimeHandles,
        task_id: TaskId,
        status: StoreTaskStatus,
        event_payload: Value,
    ) {
        let Some(te) = handles.task_engine() else {
            return;
        };
        let tenant = gap_core::ids::TenantScope::new(omni_tenant_id());
        let now = SystemClock.now_timestamp();
        let _ = te.store().transition_task(
            &tenant,
            &TaskTransitionRequest {
                task_id,
                to_status: status,
                payload_json: None,
                lease_owner: None,
                lease_expires_at: None,
                event_payload_json: event_payload.to_string(),
                now,
            },
        );
    }

    async fn launch_download_task(
        &self,
        args: &serde_json::Map<String, Value>,
    ) -> Result<(String, String), gap_core::error::NgcErrorInfo> {
        let url = req_str(args, &["url"])?;
        let raw_model = arg_str(args, &["agentModel", "agent_model"]).unwrap_or_default();
        let api_key = arg_str(args, &["apiKey", "api_key"]).unwrap_or_default();
        let base_opt = arg_str(args, &["apiBaseUrl", "api_base_url"]);
        let (agent_model, api_base_url) = self.resolve_model_and_base(&raw_model, base_opt);
        let is_playlist = arg_bool(args, &["isPlaylist", "is_playlist"]).unwrap_or(false);
        let playlist_limit = arg_u32(args, &["playlistLimit", "playlist_limit"]);
        let target_playlist = arg_str(args, &["targetPlaylist", "target_playlist"]);
        let audio_quality = arg_str(args, &["audioQuality", "audio_quality"]);
        let auto_fix_metadata = arg_bool(args, &["autoFixMetadata", "auto_fix_metadata"]);

        let library_dir = self
            .handles
            .with_watcher(|w| {
                let watched = w.watched_paths.lock().map_err(|e| e.to_string())?;
                watched
                    .first()
                    .cloned()
                    .ok_or_else(|| "Vui lòng chọn thư mục Library trước khi tải!".to_owned())
            })
            .map_err(ngc_from_domain_err)?;

        let task_uuid = TaskId::new_v7();
        let task_id_str = task_uuid.to_string();
        let (tx, _) = broadcast::channel::<ProtoTaskStatus>(32);
        let canceled = Arc::new(AtomicBool::new(false));

        let initial_status = ProtoTaskStatus {
            task_id: task_id_str.clone(),
            state: ProtoTaskState::Working as i32,
            message: format!("Downloading {url}"),
            artifacts: Vec::new(),
            input_request: String::new(),
            updated_at: None,
            seq: 1,
            error: None,
        };

        struct CancelOnAbortGuard(Arc<AtomicBool>);
        impl Drop for CancelOnAbortGuard {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }

        let mut cancel_watch_rx = tx.subscribe();
        let cancel_for_guard = Arc::clone(&canceled);
        let cancel_guard_task = tokio::spawn(async move {
            let _guard = CancelOnAbortGuard(cancel_for_guard);
            while let Ok(st) = cancel_watch_rx.recv().await {
                if matches!(
                    ProtoTaskState::try_from(st.state),
                    Ok(ProtoTaskState::Completed | ProtoTaskState::Failed | ProtoTaskState::Canceled)
                ) {
                    return;
                }
            }
        });
        let abort_handle = cancel_guard_task.abort_handle();

        if let Ok(mut map) = self.tasks.write() {
            map.insert(
                task_id_str.clone(),
                TrackedDownloadTask {
                    status: initial_status.clone(),
                    canceled: Arc::clone(&canceled),
                    abort_handle: Some(abort_handle),
                    tx: tx.clone(),
                },
            );
        }

        self.persist_initial_gap_task(task_uuid, &url);

        let handles_clone = Arc::clone(&self.handles);
        let tasks_clone = Arc::clone(&self.tasks);
        let task_id_for_sink = task_id_str.clone();
        let canceled_for_sink = Arc::clone(&canceled);
        let sink: crate::downloader::DownloadEventSink = Arc::new(move |ev_name, payload| {
            handles_clone.emit_event(ev_name, payload.clone());
            handles_clone.emit_event(
                "gap_task_progress",
                json!({
                    "taskId": task_id_for_sink,
                    "event": ev_name,
                    "payload": payload
                }),
            );

            if ev_name == "download_progress" {
                let phase = payload
                    .get("phase")
                    .and_then(Value::as_str)
                    .unwrap_or("working");
                let err_msg = payload
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let pct = payload.get("percent").and_then(Value::as_f64).unwrap_or(0.0);

                if !canceled_for_sink.load(Ordering::Relaxed) {
                    let next_state = match phase {
                        "done" => Some((
                            ProtoTaskState::Completed,
                            StoreTaskStatus::Completed,
                            "Download completed".to_owned(),
                        )),
                        "error" => Some((
                            ProtoTaskState::Failed,
                            StoreTaskStatus::Failed,
                            err_msg.to_owned(),
                        )),
                        "canceled" => Some((
                            ProtoTaskState::Canceled,
                            StoreTaskStatus::Canceled,
                            "Canceled".to_owned(),
                        )),
                        _ => None,
                    };

                    if let Ok(mut guard) = tasks_clone.write() {
                        if let Some(entry) = guard.get_mut(&task_id_for_sink) {
                            entry.status.seq += 1;
                            if let Some((proto_st, store_st, msg)) = next_state {
                                entry.status.state = proto_st as i32;
                                entry.status.message = msg;
                                Self::transition_gap_task(
                                    &handles_clone,
                                    task_uuid,
                                    store_st,
                                    payload,
                                );
                            } else {
                                entry.status.message = format!("{phase} ({pct:.0}%)");
                            }
                            let _ = entry.tx.send(entry.status.clone());
                        }
                    }
                }
            }
        });

        let msg = crate::downloader::download_youtube_svc_with_cancel(
            self.handles.app_handle.clone(),
            Some(sink),
            library_dir,
            self.handles.db_path(),
            url,
            agent_model,
            api_key,
            api_base_url,
            is_playlist,
            playlist_limit,
            target_playlist,
            audio_quality,
            auto_fix_metadata,
            Some(canceled),
        )
        .await
        .map_err(|e| {
            if let Ok(mut guard) = self.tasks.write() {
                if let Some(entry) = guard.get_mut(&task_id_str) {
                    entry.status.state = ProtoTaskState::Failed as i32;
                    entry.status.message = e.clone();
                    entry.status.seq += 1;
                    let _ = entry.tx.send(entry.status.clone());
                }
            }
            Self::transition_gap_task(
                &self.handles,
                task_uuid,
                StoreTaskStatus::Failed,
                json!({ "error": e }),
            );
            ngc_from_domain_err(e)
        })?;

        Ok((task_id_str, msg))
    }
}

impl Connector for MediaConnector {
    async fn describe(
        &self,
        _request: DescribeRequest,
        _scope: CallScope,
    ) -> NgcResult<DescribeResponse> {
        let operations = vec![
            op_desc("searchYoutube", ProtoOpKind::Query, SideEffectHint::SeNone, "Search YouTube tracks via yt-dlp without API keys.", vec![
                ex("Search songs on YouTube", "query { searchYoutube(query: \"Lofi chill\", limit: 5) { id title channel } }"),
                ex("Tìm kiếm bài hát trên YouTube", "query { searchYoutube(query: \"Sơn Tùng\", limit: 5) { id title } }"),
                ex("在YouTube上搜索歌曲", "query { searchYoutube(query: \"周杰伦\", limit: 5) { id title } }"),
            ], "", false, vec!["id"]),
            op_desc("streamYoutubeSearch", ProtoOpKind::Query, SideEffectHint::SeNone, "Desktop-only instant YouTube stream search.", vec![
                ex("Search YouTube streams for desktop playback", "query { streamYoutubeSearch(query: \"jazz\") { video_id title } }"),
                ex("Tìm luồng phát YouTube trực tiếp trên desktop", "query { streamYoutubeSearch(query: \"acoustic\") { video_id title } }"),
                ex("桌面端搜索YouTube在线流媒体", "query { streamYoutubeSearch(query: \"jazz\") { video_id title } }"),
            ], "", false, vec!["video_id"]),
            op_desc("youtubeMix", ProtoOpKind::Query, SideEffectHint::SeNone, "Fetch related YouTube dynamic mix radio recommendations for a video ID, RD mix ID, or watch?v=...&list=RD... URL.", vec![
                ex("Get YouTube mix recommendations", "query { youtubeMix(videoId: \"dQw4w9WgXcQ\", limit: 10) { id title artist duration video_id } }"),
                ex("Lấy danh sách gợi ý nhạc tương tự từ YouTube Mix", "query { youtubeMix(videoId: \"dQw4w9WgXcQ\") { id title artist } }"),
                ex("获取YouTube电台混音推荐", "query { youtubeMix(videoId: \"dQw4w9WgXcQ\") { id title artist } }"),
            ], "", false, vec!["id"]),
            op_desc("youtubePlaylist", ProtoOpKind::Query, SideEffectHint::SeNone, "Expand a static YouTube playlist (PL..., OLAK5uy_..., UU..., FL...) or dynamic RD... mix URL/ID into playable individual tracks.", vec![
                ex("Expand a YouTube playlist URL into playable tracks", "query { youtubePlaylist(playlistId: \"PL3NVXx339FHWovej5FfYCTyRrKxpatyIR\", limit: 20) { id title artist duration video_id } }"),
                ex("Mở rộng playlist YouTube tĩnh thành danh sách bài hát", "query { youtubePlaylist(url: \"https://www.youtube.com/playlist?list=PL3NVXx339FHWovej5FfYCTyRrKxpatyIR\") { id title artist } }"),
                ex("展开YouTube静态播放列表为可播放曲目", "query { youtubePlaylist(playlistId: \"PL3NVXx339FHWovej5FfYCTyRrKxpatyIR\") { id title artist } }"),
            ], "", false, vec!["id"]),
            op_desc("fetchLyrics", ProtoOpKind::Query, SideEffectHint::SeNone, "Fetch synced or plain lyrics from local cache, tags, or LRCLIB.", vec![
                ex("Fetch lyrics for a track", "query { fetchLyrics(title: \"Yellow\", artist: \"Coldplay\") { trackName artistName syncedLyrics plainLyrics source } }"),
                ex("Tìm lời bài hát theo tên bài và ca sĩ", "query { fetchLyrics(title: \"Nơi Này Có Anh\", artist: \"Sơn Tùng M-TP\") { syncedLyrics plainLyrics source } }"),
                ex("获取歌曲歌词与同步时间轴", "query { fetchLyrics(title: \"晴天\", artist: \"周杰伦\") { syncedLyrics plainLyrics source } }"),
            ], "", false, vec![]),
            op_desc("webSearch", ProtoOpKind::Query, SideEffectHint::SeNone, "Agent tool: spotlighted T2 web search (DuckDuckGo -> Wikipedia -> Obscura).", vec![
                ex("Search the web for music facts or lyrics", "query { webSearch(query: \"Coldplay Parachutes release year\") { query results } }"),
                ex("Tìm kiếm thông tin âm nhạc trên web", "query { webSearch(query: \"ý nghĩa bài hát Lạc Trôi\") { query results } }"),
                ex("搜索互联网获取音乐资料", "query { webSearch(query: \"City Pop history\") { query results } }"),
            ], "", false, vec![]),
            op_desc("imageSearch", ProtoOpKind::Query, SideEffectHint::SeNone, "Agent tool: spotlighted T2 album artwork & artist portrait search (iTunes + Wikipedia PageImages). Pass a concise artist or album name; returns verified https:// image URLs via { query urls }.", vec![
                ex("Find high-res album artwork or artist portrait URL", "query { imageSearch(query: \"Daft Punk\") { query urls } }"),
                ex("Tìm ảnh bìa album hoặc chân dung nghệ sĩ chất lượng cao", "query { imageSearch(query: \"Sơn Tùng M-TP\") { query urls } }"),
                ex("搜索高分辨率专辑封面或歌手写真图片", "query { imageSearch(query: \"周杰伦\") { query urls } }"),
            ], "", false, vec![]),
            op_desc("searchHeadphoneEq", ProtoOpKind::Query, SideEffectHint::SeNone, "Agent tool: look up 10-band AutoEQ headphone frequency compensation profile.", vec![
                ex("Find AutoEQ preset for Sony WH-1000XM5", "query { searchHeadphoneEq(query: \"Sony WH-1000XM5\") { found headphone gains } }"),
                ex("Tìm cấu hình EQ chuẩn AutoEQ cho tai nghe", "query { searchHeadphoneEq(query: \"HD 600\") { found headphone gains } }"),
                ex("查询耳机型号对应的AutoEQ均衡器配置", "query { searchHeadphoneEq(query: \"AirPods Pro 2\") { found headphone gains } }"),
            ], "", false, vec![]),
            op_desc("insertStreamTrack", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Persist a YouTube stream track into the local library index.", vec![
                ex("Insert YouTube stream track into library", "mutation { insertStreamTrack(videoId: \"abc123def45\", title: \"Demo\", artist: \"Artist\") { id video_id } }"),
                ex("Lưu bài hát phát trực tuyến vào thư viện", "mutation { insertStreamTrack(videoId: \"abc123def45\", title: \"Demo\") { id video_id } }"),
                ex("将YouTube流媒体曲目写入本地曲库", "mutation { insertStreamTrack(videoId: \"abc123def45\", title: \"Demo\") { id video_id } }"),
            ], "library.deleteTrack", true, vec!["videoId"]),
            op_desc("downloadYoutube", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Download YouTube audio/playlist as tagged MP3 via TaskEngine and SSE progress.", vec![
                ex("Download a YouTube track as MP3", "mutation { downloadYoutube(url: \"https://www.youtube.com/watch?v=dQw4w9WgXcQ\") { taskId message } }"),
                ex("Tải nhạc MP3 từ đường dẫn YouTube", "mutation { downloadYoutube(url: \"https://www.youtube.com/watch?v=dQw4w9WgXcQ\") { taskId message } }"),
                ex("从YouTube链接下载MP3音乐并自动补全标签", "mutation { downloadYoutube(url: \"https://www.youtube.com/watch?v=dQw4w9WgXcQ\") { taskId message } }"),
            ], "", true, vec!["url"]),
            op_desc("convertStreamToDownload", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Desktop-only convert cached YouTube stream track to permanent offline MP3.", vec![
                ex("Download offline copy of streaming track", "mutation { convertStreamToDownload(trackId: \"t1\") { taskId message } }"),
                ex("Tải bản nhạc ngoại tuyến từ bài đang stream", "mutation { convertStreamToDownload(trackId: \"t1\") { taskId message } }"),
                ex("将在线流媒体歌曲转换为本地离线MP3", "mutation { convertStreamToDownload(trackId: \"t1\") { taskId message } }"),
            ], "", true, vec!["trackId"]),
            op_desc("alignLyricsWithAi", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Desktop-only forced lyrics timing alignment via Python stable-ts Whisper.", vec![
                ex("Align plain lyrics timestamps with Whisper", "mutation { alignLyricsWithAi(audioPath: \"song.mp3\", plainLyrics: \"line 1\") { lrc } }"),
                ex("Đồng bộ thời gian lời bài hát bằng AI Whisper", "mutation { alignLyricsWithAi(audioPath: \"song.mp3\", plainLyrics: \"line 1\") { lrc } }"),
                ex("使用AI语音对齐生成精准滚动歌词", "mutation { alignLyricsWithAi(audioPath: \"song.mp3\", plainLyrics: \"line 1\") { lrc } }"),
            ], "", true, vec!["audioPath"]),
            op_desc("prefetchStream", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Desktop-only background prefetch of YouTube stream URL.", vec![
                ex("Prefetch upcoming YouTube stream URL", "mutation { prefetchStream(videoId: \"abc123def45\") { ok videoId } }"),
                ex("Tải trước đường dẫn phát YouTube", "mutation { prefetchStream(videoId: \"abc123def45\") { ok videoId } }"),
                ex("预加载YouTube音频流地址", "mutation { prefetchStream(videoId: \"abc123def45\") { ok videoId } }"),
            ], "", true, vec!["videoId"]),
            op_desc("downloadProgress", ProtoOpKind::Subscription, SideEffectHint::SeNone, "Stream real-time YouTube download progress, completion, error, and metadata update events.", vec![
                ex("Subscribe to live download progress events", "subscription { downloadProgress { event phase percent title error taskId payload { phase percent title error } payload_json timestamp_ms } }"),
                ex("Theo dõi tiến độ tải nhạc theo thời gian thực", "subscription { downloadProgress { event phase percent title error timestamp_ms } }"),
                ex("实时订阅下载进度与完成事件", "subscription { downloadProgress { event phase percent title error timestamp_ms } }"),
            ], "", false, vec![]),
        ];

        describe_ok_with_subs(
            "omni-music-media",
            Protocol::Custom,
            "media-v1",
            SDL,
            operations,
            vec![
                "YouTubeSearchResult",
                "StreamTrack",
                "YouTubeMixTrack",
                "LyricsResult",
                "MediaEvent",
            ],
            "Spotlighted T2 external YouTube, Web, Lyrics, AutoEQ & download tasks",
            false,
            true,
            true,
        )
    }

    async fn query(
        &self,
        request: QueryRequest,
        _scope: CallScope,
    ) -> NgcResult<BoxStream<QueryResponse>> {
        let op = strip_branch(&request.operation, "media");
        let mut args = prost_struct_to_map(request.arguments.as_ref());
        let meta = caller_meta_and_sanitize(&mut args)?;

        match op {
            "searchYoutube" => {
                let query = req_str(&args, &["query"])?;
                let limit = arg_u32(&args, &["limit"]);
                let results = tokio::task::spawn_blocking(move || {
                    crate::downloader::search_youtube(query, limit)
                })
                .await
                .map_err(|e| ngc_internal(format!("join error: {e}")))?
                .map_err(ngc_from_domain_err)?;

                let rows = results
                    .into_iter()
                    .map(|r| {
                        serde_json::to_value(r)
                            .map_err(|e| ngc_invalid(format!("serialize error: {e}")))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                ok_object_stream(rows)
            }
            "streamYoutubeSearch" => {
                Self::require_desktop(&meta, "streamYoutubeSearch")?;
                let query = req_str(&args, &["query"])?;
                let limit = arg_u32(&args, &["limit"]);
                let results = tokio::task::spawn_blocking(move || {
                    crate::downloader::search_youtube(query, limit)
                })
                .await
                .map_err(|e| ngc_internal(format!("join error: {e}")))?
                .map_err(ngc_from_domain_err)?;
                let streams: Vec<Value> = results
                    .iter()
                    .map(|r| {
                        serde_json::to_value(crate::streamer::search_result_to_stream(r))
                            .unwrap_or(Value::Null)
                    })
                    .collect();
                ok_object_stream(streams)
            }
            "youtubeMix" => {
                let target = req_str(&args, &["videoId", "video_id", "mixId", "mix_id", "url"])?;
                let limit = arg_u32(&args, &["limit"]);
                let db_guard = self
                    .handles
                    .app_handle
                    .as_ref()
                    .and_then(|app| app.try_state::<crate::db::DbState>());
                let db_ref = db_guard
                    .as_deref()
                    .or(self.handles.headless_db.as_deref());
                let tracks =
                    crate::streamer::youtube_mix_with_db(db_ref, target, limit)
                        .await
                        .map_err(ngc_from_domain_err)?;

                let rows = tracks
                    .into_iter()
                    .map(|t| {
                        serde_json::to_value(t)
                            .map_err(|e| ngc_invalid(format!("serialize error: {e}")))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                ok_object_stream(rows)
            }
            "youtubePlaylist" => {
                let target = req_str(&args, &["playlistId", "playlist_id", "url"])?;
                let limit = arg_u32(&args, &["limit"]);
                let db_guard = self
                    .handles
                    .app_handle
                    .as_ref()
                    .and_then(|app| app.try_state::<crate::db::DbState>());
                let db_ref = db_guard
                    .as_deref()
                    .or(self.handles.headless_db.as_deref());
                let tracks =
                    crate::streamer::youtube_playlist_with_db(db_ref, target, limit)
                        .await
                        .map_err(ngc_from_domain_err)?;

                let rows = tracks
                    .into_iter()
                    .map(|t| {
                        serde_json::to_value(t)
                            .map_err(|e| ngc_invalid(format!("serialize error: {e}")))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                ok_object_stream(rows)
            }
            "fetchLyrics" => {
                let title = req_str(&args, &["title"])?;
                let artist = req_str(&args, &["artist"])?;
                let duration = arg_f64(&args, &["duration"]);
                let track_id = arg_str(&args, &["trackId", "track_id"]);
                let file_path = arg_str(&args, &["filePath", "file_path"]);
                let force_refresh = arg_bool(&args, &["forceRefresh", "force_refresh"]).unwrap_or(false);
                let lrclib_id = args
                    .get("lrclibId")
                    .or_else(|| args.get("lrclib_id"))
                    .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)));
                let search_query = arg_str(&args, &["searchQuery", "search_query"]);
                let include_web_fallback =
                    arg_bool(&args, &["includeWebFallback", "include_web_fallback"]).unwrap_or(true);

                let app_opt = self.handles.app_handle.as_ref();
                let db_guard = app_opt.and_then(|a| a.try_state::<crate::db::DbState>());
                let db_ref = db_guard
                    .as_deref()
                    .or(self.handles.headless_db.as_deref());

                let res = crate::lyrics::fetch_lyrics_with_options(
                    app_opt,
                    db_ref,
                    title,
                    artist,
                    duration,
                    track_id,
                    file_path,
                    crate::lyrics::FetchLyricsOptions {
                        force_refresh,
                        lrclib_id,
                        search_query,
                        include_web_fallback,
                    },
                )
                .await
                .map_err(ngc_from_domain_err)?;
                ok_single_object_stream(res)
            }
            "webSearch" => {
                let query = req_str(&args, &["query"])?;
                let q_for_task = query.clone();
                let hits = tokio::task::spawn_blocking(move || {
                    crate::agent::perform_web_search(&q_for_task)
                })
                .await
                .map_err(|e| ngc_internal(format!("join error: {e}")))?
                .unwrap_or_default();

                ok_single_object_stream(Some(json!({
                    "query": query,
                    "results": hits
                })))
            }
            "imageSearch" => {
                let query = req_str(&args, &["query"])?;
                let q_for_task = query.clone();
                let urls = tokio::task::spawn_blocking(move || {
                    let raw = q_for_task.trim();
                    let cleaned = normalize_image_search_query(raw);
                    let mut candidates = Vec::new();
                    if let Ok(client) = reqwest::blocking::Client::builder()
                        .timeout(std::time::Duration::from_secs(6))
                        .https_only(true)
                        .user_agent("OmniMusic/0.1.0 (https://github.com/vnknowledge2014/omni-music)")
                        .build()
                    {
                        let fetch_itunes = |term: &str, entity: &str| -> Vec<String> {
                            let url = format!(
                                "https://itunes.apple.com/search?term={}&entity={entity}&limit=5",
                                urlencoding::encode(term)
                            );
                            client
                                .get(&url)
                                .send()
                                .ok()
                                .filter(|r| r.status().is_success())
                                .and_then(|r| r.json::<Value>().ok())
                                .map(|v| parse_itunes_artwork_urls(&v))
                                .unwrap_or_default()
                        };
                        let fetch_wiki = |host: &str, term: &str| -> Vec<String> {
                            let url = format!(
                                "https://{host}/w/api.php?action=query&generator=search&gsrsearch={}&gsrlimit=3&prop=pageimages&piprop=thumbnail|original&pithumbsize=800&format=json",
                                urlencoding::encode(term)
                            );
                            client
                                .get(&url)
                                .send()
                                .ok()
                                .filter(|r| r.status().is_success())
                                .and_then(|r| r.json::<Value>().ok())
                                .map(|v| parse_wikipedia_pageimage_urls(&v))
                                .unwrap_or_default()
                        };

                        // Tier 1: iTunes album/song artwork.
                        let mut itunes = fetch_itunes(raw, "album");
                        if itunes.is_empty() && !cleaned.is_empty() && cleaned != raw {
                            itunes = fetch_itunes(&cleaned, "album");
                        }
                        if itunes.is_empty() && !cleaned.is_empty() {
                            itunes = fetch_itunes(&cleaned, "song");
                        }
                        candidates.extend(itunes);

                        // Tier 2: Wikipedia PageImages for artist portraits & album covers.
                        if !cleaned.is_empty() {
                            candidates.extend(fetch_wiki("en.wikipedia.org", &cleaned));
                            if filter_valid_image_urls(candidates.clone()).len() < 3 {
                                candidates.extend(fetch_wiki("vi.wikipedia.org", &cleaned));
                            }
                        }
                    }
                    let mut valid = filter_valid_image_urls(candidates);
                    valid.truncate(8);
                    valid
                })
                .await
                .map_err(|e| ngc_internal(format!("join error: {e}")))?;

                ok_single_object_stream(Some(json!({
                    "query": query,
                    "urls": urls
                })))
            }
            "searchHeadphoneEq" => {
                let query = req_str(&args, &["query"])?;
                let q_for_task = query.clone();
                let payload = tokio::task::spawn_blocking(move || {
                    match crate::autoeq::search_headphone(&q_for_task) {
                        Ok(Some(entry)) => {
                            let name = entry.name.clone();
                            match crate::autoeq::fetch_fixed_band_eq(&entry) {
                                Ok(gains) => Ok(json!({
                                    "found": true,
                                    "headphone": name,
                                    "gains": gains
                                })),
                                Err(e) => Err(format!("Found '{name}' but EQ fetch failed: {e}")),
                            }
                        }
                        Ok(None) => Ok(json!({
                            "found": false,
                            "headphone": null,
                            "gains": []
                        })),
                        Err(e) => Err(e),
                    }
                })
                .await
                .map_err(|e| ngc_internal(format!("join error: {e}")))?
                .map_err(ngc_from_domain_err)?;

                ok_single_object_stream(Some(payload))
            }
            other => Err(ngc_invalid(format!("unknown media query `{other}`"))),
        }
    }

    async fn mutate(
        &self,
        request: MutateRequest,
        _scope: CallScope,
    ) -> NgcResult<MutateResponse> {
        let op = strip_branch(&request.operation, "media");
        let mut args = prost_struct_to_map(request.arguments.as_ref());
        let meta = caller_meta_and_sanitize(&mut args)?;

        match op {
            "insertStreamTrack" => {
                let st = Self::parse_stream_track(&args)?;
                if request.dry_run {
                    return mutate_dry_run_ok(json!({
                        "wouldInsertStreamTrack": st.video_id,
                        "title": st.title
                    }));
                }
                let id = self
                    .handles
                    .with_db_conn(|conn| crate::streamer::insert_stream_track_with_conn(conn, &st))
                    .map_err(ngc_from_domain_err)?;
                self.handles.emit_event(
                    "library-updated",
                    json!({
                        "reason": "stream_track_inserted",
                        "track_id": id,
                        "video_id": st.video_id,
                    }),
                );
                mutate_ok(json!({ "id": id, "video_id": st.video_id }), "")
            }
            "downloadYoutube" => {
                let url = req_str(&args, &["url"])?;
                if request.dry_run {
                    let valid = crate::downloader::validate_media_url(&url).map_err(ngc_invalid)?;
                    return mutate_dry_run_ok(json!({
                        "wouldDownload": valid
                    }));
                }
                let (task_id, message) = self.launch_download_task(&args).await?;
                mutate_ok(json!({ "taskId": task_id, "message": message }), "")
            }
            "convertStreamToDownload" => {
                Self::require_desktop(&meta, "convertStreamToDownload")?;
                let track_id = req_str(&args, &["trackId", "track_id"])?;
                let video_id = self
                    .handles
                    .with_db_reader(|conn| {
                        let track = crate::db::get_track_by_id(conn, &track_id)
                            .map_err(|e| e.to_string())?
                            .ok_or_else(|| "Track not found".to_owned())?;
                        if track.source_type != crate::db::SourceType::Stream {
                            return Err("Track is not a stream".to_owned());
                        }
                        track
                            .video_id
                            .clone()
                            .ok_or_else(|| "Stream track has no video_id".to_owned())
                    })
                    .map_err(ngc_from_domain_err)?;
                let url = format!("https://www.youtube.com/watch?v={video_id}");
                if request.dry_run {
                    return mutate_dry_run_ok(json!({ "wouldDownload": url, "trackId": track_id }));
                }
                args.insert("url".to_owned(), Value::String(url));
                args.insert("isPlaylist".to_owned(), Value::Bool(false));
                args.remove("is_playlist");
                args.remove("playlistLimit");
                args.remove("playlist_limit");
                args.remove("targetPlaylist");
                args.remove("target_playlist");
                let (task_id, message) = self.launch_download_task(&args).await?;
                mutate_ok(json!({ "taskId": task_id, "message": message }), "")
            }
            "alignLyricsWithAi" => {
                Self::require_desktop(&meta, "alignLyricsWithAi")?;
                let audio_path = req_str(&args, &["audioPath", "audio_path"])?;
                let mode = arg_str(&args, &["mode"]);
                let language = arg_str(&args, &["language"]);
                let is_transcribe = mode
                    .as_deref()
                    .is_some_and(|m| m.trim().eq_ignore_ascii_case("transcribe"));
                let plain_lyrics = if is_transcribe {
                    arg_str(&args, &["plainLyrics", "plain_lyrics"])
                } else {
                    Some(req_str(&args, &["plainLyrics", "plain_lyrics"])?)
                };
                if request.dry_run {
                    crate::lyrics::check_ai_sync_available().map_err(ngc_from_domain_err)?;
                    return mutate_dry_run_ok(json!({ "wouldAlign": audio_path }));
                }
                let app = self.handles.app_handle.clone().ok_or_else(|| {
                    crate::lyrics::check_ai_sync_available().err().map_or_else(
                        || ngc_from_domain_err("alignLyricsWithAi requires desktop AppHandle".to_owned()),
                        ngc_from_domain_err,
                    )
                })?;
                let lrc = crate::lyrics::align_or_transcribe_lyrics_with_ai(
                    app,
                    audio_path,
                    plain_lyrics,
                    mode,
                    language,
                )
                .await
                .map_err(ngc_from_domain_err)?;
                mutate_ok(json!({ "lrc": lrc }), "")
            }
            "prefetchStream" => {
                Self::require_desktop(&meta, "prefetchStream")?;
                let video_id = req_str(&args, &["videoId", "video_id"])?;
                if request.dry_run {
                    return mutate_dry_run_ok(json!({ "wouldPrefetch": video_id }));
                }
                crate::streamer::prefetch_stream_url(&video_id);
                mutate_ok(json!({ "ok": true, "videoId": video_id }), "")
            }
            other => Err(ngc_invalid(format!("unknown media mutation `{other}`"))),
        }
    }

    async fn start_task(
        &self,
        request: StartTaskRequest,
        _scope: CallScope,
    ) -> NgcResult<ProtoTaskStatus> {
        let op = strip_branch(&request.operation, "media");
        if op != "downloadYoutube" && op != "download_youtube" {
            return Err(ngc_invalid(format!(
                "media StartTask supports only `downloadYoutube`, got `{op}`"
            )));
        }
        let mut args = prost_struct_to_map(request.message.as_ref());
        let _meta = caller_meta_and_sanitize(&mut args)?;
        let (task_id, _msg) = self.launch_download_task(&args).await?;
        let map = self
            .tasks
            .read()
            .map_err(|_| ngc_internal("media task lock poisoned"))?;
        map.get(&task_id)
            .map(|t| t.status.clone())
            .ok_or_else(|| ngc_internal("task missing immediately after creation"))
    }

    async fn get_task(
        &self,
        request: GetTaskRequest,
        _scope: CallScope,
    ) -> NgcResult<ProtoTaskStatus> {
        let map = self
            .tasks
            .read()
            .map_err(|_| ngc_internal("media task lock poisoned"))?;
        map.get(&request.task_id)
            .map(|t| t.status.clone())
            .ok_or_else(|| ngc_invalid(format!("unknown media task `{}`", request.task_id)))
    }

    async fn cancel_task(
        &self,
        request: CancelTaskRequest,
        _scope: CallScope,
    ) -> NgcResult<ProtoTaskStatus> {
        let status_clone = {
            let mut map = self
                .tasks
                .write()
                .map_err(|_| ngc_internal("media task lock poisoned"))?;
            let entry = map
                .get_mut(&request.task_id)
                .ok_or_else(|| ngc_invalid(format!("unknown media task `{}`", request.task_id)))?;
            entry.canceled.store(true, Ordering::Relaxed);
            if let Some(abort_handle) = entry.abort_handle.take() {
                abort_handle.abort();
            }
            entry.status.state = ProtoTaskState::Canceled as i32;
            entry.status.message = if request.reason.is_empty() {
                "Canceled".to_owned()
            } else {
                request.reason.clone()
            };
            entry.status.seq += 1;
            let _ = entry.tx.send(entry.status.clone());
            entry.status.clone()
        };

        if let Ok(tid) = TaskId::parse(&request.task_id) {
            Self::transition_gap_task(
                &self.handles,
                tid,
                StoreTaskStatus::Canceled,
                json!({
                    "phase": "canceled",
                    "reason": status_clone.message,
                }),
            );
        }
        Ok(status_clone)
    }

    async fn watch_task(
        &self,
        request: WatchTaskRequest,
        _scope: CallScope,
    ) -> NgcResult<BoxStream<ProtoTaskStatus>> {
        let (snapshot, rx) = {
            let map = self
                .tasks
                .read()
                .map_err(|_| ngc_internal("media task lock poisoned"))?;
            let entry = map
                .get(&request.task_id)
                .ok_or_else(|| ngc_invalid(format!("unknown media task `{}`", request.task_id)))?;
            (entry.status.clone(), entry.tx.subscribe())
        };

        let s: Pin<Box<dyn futures_util::Stream<Item = NgcResult<ProtoTaskStatus>> + Send>> =
            Box::pin(async_stream_task_watch(snapshot, request.from_seq, rx));
        Ok(s)
    }

    async fn subscribe(
        &self,
        request: SubscribeRequest,
        scope: CallScope,
    ) -> NgcResult<BoxStream<Event>> {
        let op = strip_branch(&request.operation, "media");
        if op != "downloadProgress" && op != "download_progress" {
            return Err(ngc_invalid(format!("unknown media subscription `{op}`")));
        }

        let mut args = prost_struct_to_map(request.arguments.as_ref());
        let _meta = caller_meta_and_sanitize(&mut args)?;

        let rx = self.handles.subscribe_events();
        Ok(broadcast_events_stream(rx, scope.cancel, |ev_name, ev_payload| {
            let is_media_ev = matches!(
                ev_name,
                "download_progress"
                    | "download-progress"
                    | "download-complete"
                    | "download-error"
                    | "agent-download-finished"
                    | "metadata_fixed"
                    | "gap_task_progress"
                    | "stream-progress"
                    | "stream-buffered"
                    | "stream-upgrade-available"
                    | "agent-download"
                    | "agent-ai-sync-lyrics"
            );
            if !is_media_ev || crate::is_host_local_event(ev_name) {
                return None;
            }
            let payload_json = ev_payload.to_string();
            let inner_payload = ev_payload.get("payload").unwrap_or(&ev_payload);
            let phase = inner_payload
                .get("phase")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| match ev_name {
                    "download-complete" | "agent-download-finished" => Some("done".to_owned()),
                    "download-error" => Some("error".to_owned()),
                    _ => None,
                });
            let percent = inner_payload.get("percent").cloned();
            let title = inner_payload.get("title").and_then(Value::as_str);
            let error = inner_payload
                .get("error")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty());
            let task_id = ev_payload
                .get("taskId")
                .or_else(|| ev_payload.get("task_id"))
                .and_then(Value::as_str);
            let outer_obj = ev_payload.as_object();
            let detail = ev_payload.as_str().map(str::to_owned).or_else(|| {
                outer_obj
                    .and_then(|m| m.get("detail").and_then(Value::as_str))
                    .map(str::to_owned)
            });

            let typed_payload = json!({
                "phase": phase,
                "percent": percent,
                "title": title,
                "error": error,
                "url": outer_obj.and_then(|m| m.get("url")).and_then(Value::as_str),
                "successCount": outer_obj.and_then(|m| m.get("successCount")).and_then(Value::as_i64),
                "successTracks": outer_obj.and_then(|m| m.get("successTracks")).cloned(),
                "errors": outer_obj.and_then(|m| m.get("errors")).cloned(),
                "targetPlaylist": outer_obj.and_then(|m| m.get("targetPlaylist")).and_then(Value::as_str),
                "agentSessionId": outer_obj
                    .and_then(|m| m.get("agentSessionId").or_else(|| m.get("agent_session_id")))
                    .and_then(Value::as_str),
                "taskId": task_id,
                "event": outer_obj.and_then(|m| m.get("event")).and_then(Value::as_str),
                "detail": detail,
                "video_id": outer_obj.and_then(|m| m.get("video_id").or_else(|| m.get("videoId"))).and_then(Value::as_str),
                "stream_video_id": outer_obj.and_then(|m| m.get("stream_video_id")).and_then(Value::as_str),
                "local_track_id": outer_obj.and_then(|m| m.get("local_track_id")).and_then(Value::as_str),
                "local_file_path": outer_obj.and_then(|m| m.get("local_file_path")).and_then(Value::as_str),
                "offset_seconds": outer_obj.and_then(|m| m.get("offset_seconds")).and_then(Value::as_f64),
            });

            Some(json!({
                "event": ev_name,
                "phase": phase,
                "percent": percent,
                "title": title,
                "error": error,
                "taskId": task_id,
                "payload": typed_payload,
                "payload_json": payload_json,
                "timestamp_ms": now_unix_ms(),
            }))
        }))
    }
}

fn is_terminal_proto_state(state: i32) -> bool {
    matches!(
        ProtoTaskState::try_from(state).ok(),
        Some(
            ProtoTaskState::Completed
                | ProtoTaskState::Failed
                | ProtoTaskState::Canceled
                | ProtoTaskState::Rejected
        )
    )
}

fn async_stream_task_watch(
    snapshot: ProtoTaskStatus,
    from_seq: u64,
    rx: broadcast::Receiver<ProtoTaskStatus>,
) -> impl futures_util::Stream<Item = NgcResult<ProtoTaskStatus>> {
    struct WatchState {
        pending_initial: Option<ProtoTaskStatus>,
        last_seq: u64,
        from_seq: u64,
        done: bool,
        rx: broadcast::Receiver<ProtoTaskStatus>,
    }

    let initial_done = is_terminal_proto_state(snapshot.state);
    let init_state = WatchState {
        pending_initial: if snapshot.seq >= from_seq {
            Some(snapshot.clone())
        } else {
            None
        },
        last_seq: snapshot.seq,
        from_seq,
        done: initial_done,
        rx,
    };

    stream::unfold(init_state, |mut st| async move {
        if let Some(init) = st.pending_initial.take() {
            return Some((Ok(init), st));
        }
        if st.done {
            return None;
        }
        loop {
            match st.rx.recv().await {
                Ok(next) => {
                    if next.seq < st.from_seq || next.seq <= st.last_seq {
                        continue;
                    }
                    st.last_seq = next.seq;
                    if is_terminal_proto_state(next.state) {
                        st.done = true;
                    }
                    return Some((Ok(next), st));
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    })
}

#[allow(dead_code)]
fn _trust_tier_assertion() -> TrustTier {
    TrustTier::T2
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt as _;
    use std::time::Duration;

    #[tokio::test]
    async fn media_subscribe_forwards_stream_progress_buffered_and_upgrade() {
        let dir = tempfile::TempDir::new().unwrap();
        let handles = OmniRuntimeHandles::for_test(dir.path()).unwrap();
        let conn = MediaConnector::new(Arc::clone(&handles));
        let scope = CallScope::for_test(tokio::time::Instant::now() + Duration::from_secs(5));
        let cancel = scope.cancel.clone();
        let mut stream = conn
            .subscribe(
                SubscribeRequest {
                    operation: "media.downloadProgress".to_owned(),
                    ..Default::default()
                },
                scope,
            )
            .await
            .unwrap();

        handles.emit_event("fix-metadata-progress", json!({ "step": "done" }));
        handles.emit_event(
            "stream-progress",
            json!({ "video_id": "yt123", "percent": 65.0, "phase": "downloading" }),
        );
        handles.emit_event("stream-buffered", json!({ "video_id": "yt123" }));
        handles.emit_event(
            "stream-upgrade-available",
            json!({
                "stream_video_id": "yt123",
                "local_track_id": "loc1",
                "local_file_path": "/tmp/a.mp3",
                "offset_seconds": 12.5,
            }),
        );

        let ev1 = tokio::time::timeout(Duration::from_secs(2), stream.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let m1 = prost_struct_to_map(ev1.payload.as_ref());
        assert_eq!(m1.get("event").and_then(Value::as_str), Some("stream-progress"));
        assert_eq!(m1.get("phase").and_then(Value::as_str), Some("downloading"));
        assert_eq!(m1.get("percent").and_then(Value::as_f64), Some(65.0));

        let ev2 = tokio::time::timeout(Duration::from_secs(2), stream.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let m2 = prost_struct_to_map(ev2.payload.as_ref());
        assert_eq!(m2.get("event").and_then(Value::as_str), Some("stream-buffered"));

        let ev3 = tokio::time::timeout(Duration::from_secs(2), stream.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let m3 = prost_struct_to_map(ev3.payload.as_ref());
        assert_eq!(
            m3.get("event").and_then(Value::as_str),
            Some("stream-upgrade-available")
        );
        let p3 = m3.get("payload").and_then(Value::as_object).unwrap();
        assert_eq!(
            p3.get("stream_video_id").and_then(Value::as_str),
            Some("yt123")
        );
        cancel.cancel();
    }

    #[test]
    fn image_search_helpers_normalize_parse_and_filter_urls() {
        assert_eq!(
            normalize_image_search_query("Ava Max artist official portrait high quality"),
            "Ava Max"
        );
        assert_eq!(
            normalize_image_search_query("Tìm ảnh bìa chân dung chất lượng cao cho Ava Max"),
            "Ava Max"
        );
        assert_eq!(normalize_image_search_query("artist portrait"), "artist portrait");

        let itunes = json!({
            "results": [
                { "artworkUrl100": "https://is1-ssl.mzstatic.com/image/thumb/a/100x100bb.jpg" },
                { "artworkUrl100": "http://insecure.example.com/100x100bb.jpg" }
            ]
        });
        assert_eq!(
            parse_itunes_artwork_urls(&itunes),
            vec!["https://is1-ssl.mzstatic.com/image/thumb/a/600x600bb.jpg"]
        );

        let wiki = json!({
            "query": {
                "pages": {
                    "1": { "original": { "source": "https://upload.wikimedia.org/wikipedia/commons/a/ava.jpg" } },
                    "2": { "thumbnail": { "source": "https://upload.wikimedia.org/wikipedia/commons/b/flag.svg" } },
                    "3": { "thumbnail": { "source": "https://upload.wikimedia.org/wikipedia/commons/c/cover.png" } }
                }
            }
        });
        let wiki_urls = parse_wikipedia_pageimage_urls(&wiki);
        assert_eq!(wiki_urls.len(), 2);
        assert!(wiki_urls.iter().any(|u| u.ends_with("/ava.jpg")));
        assert!(wiki_urls.iter().any(|u| u.ends_with("/cover.png")));

        let filtered = filter_valid_image_urls(vec![
            "Ava Max Album Covers: Discover HD artwork".to_owned(),
            "http://example.com/a.jpg".to_owned(),
            "javascript:alert(1)".to_owned(),
            "https://127.0.0.1/secret.png".to_owned(),
            "https://upload.wikimedia.org/wikipedia/commons/a/ava.jpg".to_owned(),
            "https://upload.wikimedia.org/wikipedia/commons/a/ava.jpg".to_owned(),
        ]);
        assert_eq!(
            filtered,
            vec!["https://upload.wikimedia.org/wikipedia/commons/a/ava.jpg"]
        );
    }
}
