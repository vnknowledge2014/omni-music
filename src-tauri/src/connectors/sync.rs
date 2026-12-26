//! `sync` GAP Connector (`TrustTier::T0`, 9 operations).
//!
//! Handles cross-device Spotify-Connect style playback snapshots (`getPlaybackState`,
//! `publishPlaybackState`, `sendRemoteCommand`) and targeted SSE browser/self client control
//! (`clientPlaybackAction`, `clientQueueAction`, `clientNavigateUi`, `clientSleepTimer`,
//! `clientRoomAction`), strictly scoped to `target_device_id` so remote browser/guest callers
//! never command Mac host hardware speakers directly.

use std::sync::Arc;

use tauri::Manager;
use gap_ngc_sdk::connector::{BoxStream, CallScope, Connector, NgcResult};
use gap_proto::ngc::v1::{
    DescribeRequest, DescribeResponse, Event, MutateRequest, MutateResponse,
    OpKind as ProtoOpKind, Protocol, QueryRequest, QueryResponse, SideEffectHint,
    SubscribeRequest,
};
use serde_json::{Value, json};

use crate::connectors::{
    CallerMeta, OmniRuntimeHandles, arg_f64, arg_str, arg_string_vec, arg_val,
    broadcast_events_stream, caller_meta_and_sanitize, describe_ok_with_subs, ex,
    mutate_dry_run_ok, mutate_ok, ngc_from_domain_err, ngc_invalid, now_unix_ms,
    ok_single_object_stream, op_desc, prost_struct_to_map, req_str, strip_branch,
    with_op_annotations,
};

const SDL: &str = r#"
type PlaybackTrackSummary {
    id: ID
    title: String
    artist: String
    album: String
    duration: String
    duration_seconds: Float
    cover: String
    cover_url: String
    rawCoverUrl: String
    file_path: String
    source: String
    source_type: String
    video_id: String
    youtube_id: String
    bpm: Float
    genre: String
    year: Int
    track_number: Int
    play_count: Int
    is_favorite: Boolean
    lyrics: String
    eq_gains: [Float!]
}

type PlaybackState {
    device_id: ID!
    device_name: String!
    track: PlaybackTrackSummary
    position_seconds: Float!
    duration_seconds: Float!
    is_playing: Boolean!
    volume: Float!
    shuffle: Boolean!
    repeat_mode: String!
    updated_at: Int!
    updated_at_ms: Float!
    queue: [PlaybackTrackSummary!]
}

type SyncCommandPayload {
    action: String
    target: String
    query: String
    value: Float
    band: Int
    gain: Float
    gains: [Float!]
    minutes: Float
    position: Int
    from: Int
    to: Int
    tab: String
    track: PlaybackTrackSummary
    tracks: [PlaybackTrackSummary!]
    target_device_id: ID
}

type SyncAck {
    ok: Boolean!
}

type ClientPlaybackResult {
    ok: Boolean!
    event: String!
    targetDeviceId: ID
    action: String
    target: String
    payload: SyncCommandPayload
}

type ClientQueueResult {
    ok: Boolean!
    event: String
    scope: String
    targetDeviceId: ID
    queue: [PlaybackTrackSummary!]
    payload: SyncCommandPayload
}

type ClientNavigateResult {
    ok: Boolean!
    event: String!
    targetDeviceId: ID
    tab: String!
}

type ClientSleepTimerResult {
    ok: Boolean!
    event: String!
    targetDeviceId: ID
    minutes: Float!
}

type ClientRoomResult {
    ok: Boolean!
    event: String!
    action: String!
    roomId: ID
    targetDeviceId: ID
    autoPlay: Boolean
    playbackSource: String
}

type SyncEvent {
    event: String!
    device_id: ID
    target_device_id: ID
    command: String
    action: String
    tab: String
    minutes: Float
    value: Float
    snapshot: PlaybackState
    payload_json: String
    timestamp_ms: Float!
}

input PlaybackTrackInput {
    id: ID
    title: String
    artist: String
    album: String
    duration: String
    duration_seconds: Float
    cover: String
    cover_url: String
    coverUrl: String
    rawCoverUrl: String
    file_path: String
    filePath: String
    source: String
    source_type: String
    sourceType: String
    video_id: String
    videoId: String
    youtube_id: String
    bpm: Float
    genre: String
    year: Int
    track_number: Int
    play_count: Int
    playCount: Int
    is_favorite: Boolean
    isFavorite: Boolean
    lyrics: String
    eq_gains: [Float!]
}

input PlaybackSnapshotInput {
    device_id: ID
    deviceId: ID
    device_name: String
    deviceName: String
    track: PlaybackTrackInput
    position_seconds: Float
    positionSeconds: Float
    position: Float
    duration_seconds: Float
    durationSeconds: Float
    is_playing: Boolean
    isPlaying: Boolean
    volume: Float
    shuffle: Boolean
    repeat_mode: String
    repeatMode: String
    updated_at: Int
    updatedAt: Int
    updated_at_ms: Float
    updatedAtMs: Float
    queue: [PlaybackTrackInput!]
}

input RemoteCommandPayloadInput {
    track: PlaybackTrackInput
    ids: [ID!]
    index: Int
    mode: String
    preset: String
    name: String
    band: Int
    gain: Float
    gains: [Float!]
    enabled: Boolean
    duration: Float
    seconds: Float
    crossfade: Float
    value: Float
    target_device_id: ID
    targetDeviceId: ID
}

type Query {
    getPlaybackState: PlaybackState
}

type Mutation {
    publishPlaybackState(
        snapshot: PlaybackSnapshotInput,
        deviceId: ID,
        device_id: ID,
        deviceName: String,
        device_name: String,
        isPlaying: Boolean,
        is_playing: Boolean,
        positionSeconds: Float,
        position_seconds: Float,
        volume: Float,
        track: PlaybackTrackInput,
        queue: [PlaybackTrackInput!],
        shuffle: Boolean,
        repeatMode: String,
        repeat_mode: String
    ): SyncAck!

    sendRemoteCommand(
        command: String!,
        fromDeviceId: ID,
        from_device_id: ID,
        targetDeviceId: ID,
        target_device_id: ID,
        value: Float,
        payload: RemoteCommandPayloadInput
    ): SyncAck!

    clientPlaybackAction(
        action: String!,
        value: Float,
        query: String,
        preset: String,
        target: String,
        band: Int,
        gain: Float,
        gains: [Float!],
        targetDeviceId: ID,
        target_device_id: ID,
        deviceId: ID,
        device_id: ID,
        requesterDeviceId: ID,
        requester_device_id: ID
    ): ClientPlaybackResult!

    clientQueueAction(
        action: String!,
        trackId: ID,
        track_id: ID,
        trackQuery: String,
        track_query: String,
        query: String,
        tracks: [String!],
        trackIds: [ID!],
        position: Int,
        from: Int,
        to: Int,
        targetDeviceId: ID,
        target_device_id: ID,
        deviceId: ID,
        device_id: ID,
        requesterDeviceId: ID,
        requester_device_id: ID
    ): ClientQueueResult!

    clientNavigateUi(
        tab: String!,
        targetDeviceId: ID,
        target_device_id: ID,
        deviceId: ID,
        device_id: ID,
        requesterDeviceId: ID,
        requester_device_id: ID
    ): ClientNavigateResult!

    clientSleepTimer(
        minutes: Float!,
        targetDeviceId: ID,
        target_device_id: ID,
        deviceId: ID,
        device_id: ID,
        requesterDeviceId: ID,
        requester_device_id: ID
    ): ClientSleepTimerResult!

    clientRoomAction(
        action: String!,
        roomId: ID,
        room_id: ID,
        password: String,
        autoPlay: Boolean,
        auto_play: Boolean,
        playbackSource: String,
        playback_source: String,
        targetDeviceId: ID,
        target_device_id: ID,
        deviceId: ID,
        device_id: ID,
        requesterDeviceId: ID,
        requester_device_id: ID
    ): ClientRoomResult!
}

type Subscription {
    playbackStateChanged: SyncEvent!
}
"#;

pub(crate) fn normalize_navigate_tab(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "home" => Some("home"),
        "search" => Some("search"),
        "library" | "all" | "all_tracks" | "all-tracks" | "tracks" | "songs" => Some("library"),
        "playlists" | "playlist" => Some("playlists"),
        "rooms" | "room" | "listening_rooms" | "listening-rooms" => Some("rooms"),
        "albums" | "album" => Some("albums"),
        "artists" | "artist" | "artist-view" | "artist_view" => Some("artists"),
        "favorites" | "favorite" | "favourites" | "favourite" | "liked" | "liked_songs" => {
            Some("favorites")
        }
        "eq" | "equalizer" | "equaliser" => Some("eq"),
        "download" | "downloads" => Some("download"),
        "settings" | "setting" | "preferences" => Some("settings"),
        "lyrics" | "lyric" => Some("lyrics"),
        "queue" | "up_next" | "up-next" => Some("queue"),
        "shazam" => Some("shazam"),
        _ => None,
    }
}

fn normalize_track_summary(val: Value) -> Value {
    match val {
        Value::Null => Value::Null,
        Value::Object(mut map) => {
            for (camel, snake) in [
                ("coverUrl", "cover_url"),
                ("filePath", "file_path"),
                ("sourceType", "source_type"),
                ("videoId", "video_id"),
                ("playCount", "play_count"),
                ("isFavorite", "is_favorite"),
            ] {
                if !map.contains_key(snake) {
                    if let Some(v) = map.get(camel).cloned() {
                        map.insert(snake.to_owned(), v);
                    }
                }
            }
            if let Some(Value::Number(num)) = map.get("duration").cloned() {
                if !map.contains_key("duration_seconds") {
                    map.insert("duration_seconds".to_owned(), Value::Number(num.clone()));
                }
                map.insert("duration".to_owned(), Value::String(num.to_string()));
            }
            if let Some(Value::Object(lobj)) = map.get("lyrics").cloned() {
                let text = lobj
                    .get("lrc_content")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| Value::Object(lobj).to_string());
                map.insert("lyrics".to_owned(), Value::String(text));
            }
            Value::Object(map)
        }
        other => json!({ "id": other.to_string() }),
    }
}

fn normalize_snapshot_json(val: Value) -> Value {
    let Value::Object(mut map) = val else {
        return val;
    };
    if let Some(t) = map.remove("track") {
        map.insert("track".to_owned(), normalize_track_summary(t));
    }
    if let Some(Value::Array(q)) = map.remove("queue") {
        let normalized: Vec<Value> = q.into_iter().map(normalize_track_summary).collect();
        map.insert("queue".to_owned(), Value::Array(normalized));
    }
    Value::Object(map)
}

pub struct SyncConnector {
    handles: Arc<OmniRuntimeHandles>,
}

impl SyncConnector {
    #[must_use]
    pub fn new(handles: Arc<OmniRuntimeHandles>) -> Self {
        Self { handles }
    }

    fn resolve_client_target(
        &self,
        args: &serde_json::Map<String, Value>,
        meta: &CallerMeta,
    ) -> Result<Option<String>, String> {
        let explicit = arg_str(
            args,
            &[
                "targetDeviceId",
                "target_device_id",
                "requesterDeviceId",
                "requester_device_id",
                "deviceId",
                "device_id",
            ],
        )
        .map(|s| {
            let trimmed = s.trim();
            if trimmed.eq_ignore_ascii_case("desktop") {
                "desktop".to_owned()
            } else {
                trimmed.to_owned()
            }
        })
        .filter(|s| !s.is_empty());

        if let Some(paired_id) = meta.paired_device_id.as_deref() {
            if let Some(ref target) = explicit {
                if (target != paired_id
                    || target.eq_ignore_ascii_case("desktop")
                    || target.eq_ignore_ascii_case("host"))
                    && meta.permission != "write"
                {
                    return Err(format!(
                        "403: Paired {} caller cannot control another device ({target})",
                        meta.permission
                    ));
                }
            }
            if let Some(ref action_target) = meta.action_target_device_id {
                if (action_target != paired_id
                    || action_target.eq_ignore_ascii_case("desktop")
                    || action_target.eq_ignore_ascii_case("host"))
                    && meta.permission != "write"
                {
                    return Err(format!(
                        "403: Paired {} caller cannot control another device ({action_target})",
                        meta.permission
                    ));
                }
            }
            let resolved = explicit
                .or_else(|| meta.action_target_device_id.clone())
                .unwrap_or_else(|| {
                    if meta.permission == "write" && paired_id.starts_with("peer:") {
                        "desktop".to_owned()
                    } else {
                        paired_id.to_owned()
                    }
                });
            return Ok(Some(resolved));
        }

        if meta.is_guest || (meta.permission != "write" && !meta.is_desktop_ipc) {
            let Some(target) = explicit else {
                return Err(
                    "403: targetDeviceId/deviceId is required for remote client SSE actions"
                        .to_owned(),
                );
            };
            if target.eq_ignore_ascii_case("desktop") || target.eq_ignore_ascii_case("host") {
                return Err(
                    "403: Remote guest/read caller cannot target desktop host speakers"
                        .to_owned(),
                );
            }
            return Ok(Some(target));
        }

        if !meta.is_desktop_ipc && meta.permission == "playback" {
            // Playback-tier caller without pairing still should pass an explicit target
            // unless admin-web is explicitly targeting the host queue.
            return Ok(explicit);
        }

        Ok(explicit.or_else(|| meta.action_target_device_id.clone()))
    }

    fn parse_playback_snapshot(
        args: &serde_json::Map<String, Value>,
        meta: &CallerMeta,
    ) -> Result<crate::playback_sync::PlaybackSnapshot, String> {
        let mut raw_map = if let Some(Value::Object(m)) = arg_val(args, &["snapshot", "state"]) {
            m.clone()
        } else {
            args.clone()
        };
        let aliases = [
            ("deviceId", "device_id"),
            ("deviceName", "device_name"),
            ("isPlaying", "is_playing"),
            ("positionSeconds", "position_seconds"),
            ("position", "position_seconds"),
            ("durationSeconds", "duration_seconds"),
            ("duration", "duration_seconds"),
            ("repeatMode", "repeat_mode"),
            ("updatedAt", "updated_at"),
            ("updatedAtMs", "updated_at_ms"),
        ];
        for (camel, snake) in aliases {
            if !raw_map.contains_key(snake) {
                if let Some(v) = raw_map.get(camel).cloned() {
                    raw_map.insert(snake.to_owned(), v);
                }
            }
        }
        if !raw_map.contains_key("device_id") {
            let fallback_dev = meta
                .paired_device_id
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| {
                    if meta.is_desktop_ipc {
                        "desktop".to_owned()
                    } else {
                        "anonymous".to_owned()
                    }
                });
            raw_map.insert("device_id".to_owned(), Value::String(fallback_dev));
        }
        serde_json::from_value::<crate::playback_sync::PlaybackSnapshot>(Value::Object(raw_map))
            .map_err(|e| format!("Invalid playback snapshot arguments: {e}"))
    }
}

impl Connector for SyncConnector {
    async fn describe(
        &self,
        _request: DescribeRequest,
        _scope: CallScope,
    ) -> NgcResult<DescribeResponse> {
        let operations = vec![
            op_desc(
                "getPlaybackState",
                ProtoOpKind::Query,
                SideEffectHint::SeNone,
                "Get current cross-device playback state snapshot.",
                vec![
                    ex("Get current cross-device playback state", "query { getPlaybackState { device_id device_name is_playing position_seconds duration_seconds volume shuffle repeat_mode updated_at updated_at_ms track { id title artist album duration cover_url } } }"),
                    ex("Xem trạng thái phát nhạc hiện tại trên các thiết bị", "query { getPlaybackState { device_id device_name is_playing position_seconds track { id title artist } } }"),
                    ex("获取跨设备播放状态", "query { getPlaybackState { device_id device_name is_playing position_seconds track { id title artist } } }"),
                ],
                "",
                false,
                vec![],
            ),
            op_desc(
                "publishPlaybackState",
                ProtoOpKind::Mutation,
                SideEffectHint::SeNone,
                "Publish local or remote device playback snapshot for cross-device sync.",
                vec![
                    ex("Publish current playback state for sync", "mutation { publishPlaybackState(deviceId: \"web-1\", isPlaying: true) { ok } }"),
                    ex("Đồng bộ trạng thái phát nhạc của thiết bị", "mutation { publishPlaybackState(deviceId: \"web-1\", isPlaying: true) { ok } }"),
                    ex("发布设备播放状态同步", "mutation { publishPlaybackState(deviceId: \"web-1\", isPlaying: true) { ok } }"),
                ],
                "",
                true,
                vec!["deviceId"],
            ),
            with_op_annotations(
                op_desc(
                    "sendRemoteCommand",
                    ProtoOpKind::Mutation,
                    SideEffectHint::SeNone,
                    "Send Spotify-Connect style playback command to another device. Supported commands: play, pause, stop, next, prev, previous, seek, set_volume, mute, unmute, set_crossfade, transfer, enqueue, insert_next, reorder_queue, clear_queue, remove_queue_index, play_track, set_shuffle, shuffle_toggle, set_repeat (payload.mode: none|all|one), repeat_cycle, apply_eq_preset, set_eq_band, reset_eq, set_auto_eq.",
                    vec![
                        ex("Pause playback on remote active device", "mutation { sendRemoteCommand(command: \"pause\") { ok } }"),
                        ex("Điều khiển phát nhạc từ xa sang thiết bị khác", "mutation { sendRemoteCommand(command: \"next\") { ok } }"),
                        ex("向其他设备发送远程播放控制命令", "mutation { sendRemoteCommand(command: \"pause\") { ok } }"),
                    ],
                    "",
                    true,
                    vec!["command"],
                ),
                &[
                    (
                        "valid_values.command",
                        "play,pause,stop,next,prev,previous,seek,set_volume,mute,unmute,set_crossfade,transfer,enqueue,insert_next,reorder_queue,clear_queue,remove_queue_index,play_track,set_shuffle,shuffle_toggle,set_repeat,repeat_cycle,apply_eq_preset,set_eq_band,reset_eq,set_auto_eq",
                    ),
                    ("valid_values.payload.mode", "none,all,one"),
                ],
            ),
            with_op_annotations(
                op_desc(
                    "clientPlaybackAction",
                    ProtoOpKind::Mutation,
                    SideEffectHint::SeNone,
                    "Agent SSE tool: send targeted playback or EQ control event to desktop or requesting client. Supported actions: play, resume, play_track, pause, stop, next, previous, prev, seek, set_volume, volume, mute, unmute, set_crossfade, toggle_shuffle, shuffle_on, shuffle_off, cycle_repeat, repeat_none, repeat_all, repeat_one, apply_preset, apply_eq_preset, set_band, set_eq_band, restore_gains, reset_eq, reset.",
                    vec![
                        ex("Control browser client playback via SSE", "mutation { clientPlaybackAction(action: \"pause\", targetDeviceId: \"web-1\") { ok event targetDeviceId action payload { action targetDeviceId: target_device_id } } }"),
                        ex("Play a specific track on the desktop player", "mutation { clientPlaybackAction(action: \"play_track\", target: \"t1\", targetDeviceId: \"desktop\") { ok event targetDeviceId action } }"),
                        ex("Điều khiển trình phát trên thiết bị khách qua SSE", "mutation { clientPlaybackAction(action: \"next\", targetDeviceId: \"web-1\") { ok event targetDeviceId } }"),
                        ex("通过SSE控制客户端浏览器播放", "mutation { clientPlaybackAction(action: \"play\", targetDeviceId: \"web-1\") { ok event targetDeviceId } }"),
                    ],
                    "",
                    true,
                    vec!["targetDeviceId"],
                ),
                &[(
                    "valid_values.action",
                    "play,resume,play_track,pause,stop,next,previous,prev,seek,set_volume,volume,mute,unmute,set_crossfade,toggle_shuffle,shuffle_on,shuffle_off,cycle_repeat,repeat_none,repeat_all,repeat_one,apply_preset,apply_eq_preset,set_band,set_eq_band,restore_gains,reset_eq,reset",
                )],
            ),
            with_op_annotations(
                op_desc(
                    "clientQueueAction",
                    ProtoOpKind::Mutation,
                    SideEffectHint::SeNone,
                    "Agent SSE tool: inspect or update personal client playback queue via targeted SSE. Supported actions: show, get, list, add, play_next, remove, reorder, clear.",
                    vec![
                        ex("Show or clear client playback queue via SSE", "mutation { clientQueueAction(action: \"show\", targetDeviceId: \"web-1\") { ok scope targetDeviceId queue { id title artist duration } } }"),
                        ex("Xem hoặc quản lý hàng đợi phát nhạc cá nhân", "mutation { clientQueueAction(action: \"clear\", targetDeviceId: \"web-1\") { ok event targetDeviceId } }"),
                        ex("查看或操作客户端个人播放队列", "mutation { clientQueueAction(action: \"show\", targetDeviceId: \"web-1\") { ok scope targetDeviceId queue { id title } } }"),
                    ],
                    "",
                    true,
                    vec!["targetDeviceId"],
                ),
                &[(
                    "valid_values.action",
                    "show,get,list,add,play_next,remove,reorder,clear",
                )],
            ),
            with_op_annotations(
                op_desc(
                    "clientNavigateUi",
                    ProtoOpKind::Mutation,
                    SideEffectHint::SeNone,
                    "Agent SSE tool: navigate requesting client UI to a valid tab. Valid tab values: home, search, library, playlists, rooms, albums, artists, favorites, eq, download, settings, lyrics, queue, shazam.",
                    vec![
                        ex("Navigate client UI to listening rooms tab", "mutation { clientNavigateUi(tab: \"rooms\", targetDeviceId: \"web-1\") { ok event targetDeviceId tab } }"),
                        ex("Chuyển tab giao diện trên trình duyệt khách", "mutation { clientNavigateUi(tab: \"library\", targetDeviceId: \"web-1\") { ok event targetDeviceId tab } }"),
                        ex("在客户端界面跳转到指定标签页", "mutation { clientNavigateUi(tab: \"rooms\", targetDeviceId: \"web-1\") { ok event targetDeviceId tab } }"),
                    ],
                    "",
                    true,
                    vec!["tab"],
                ),
                &[(
                    "valid_values.tab",
                    "home,search,library,playlists,rooms,albums,artists,favorites,eq,download,settings,lyrics,queue,shazam",
                )],
            ),
            op_desc(
                "clientSleepTimer",
                ProtoOpKind::Mutation,
                SideEffectHint::SeNone,
                "Agent SSE tool: set or cancel sleep timer on the requesting client device via targeted SSE.",
                vec![
                    ex("Set 30-minute sleep timer on client", "mutation { clientSleepTimer(minutes: 30, targetDeviceId: \"web-1\") { ok event targetDeviceId minutes } }"),
                    ex("Hẹn giờ tắt nhạc cho thiết bị khách", "mutation { clientSleepTimer(minutes: 15, targetDeviceId: \"web-1\") { ok event targetDeviceId minutes } }"),
                    ex("为客户端设置睡眠定时关闭", "mutation { clientSleepTimer(minutes: 30, targetDeviceId: \"web-1\") { ok event targetDeviceId minutes } }"),
                ],
                "",
                true,
                vec!["targetDeviceId"],
            ),
            with_op_annotations(
                op_desc(
                    "clientRoomAction",
                    ProtoOpKind::Mutation,
                    SideEffectHint::SeNone,
                    "Direct a target client device (targetDeviceId: \"desktop\" or self) to join/leave a listening room or switch playback source. Valid action values: join (aliases: sync_joined, enter), leave (aliases: sync_left, exit), switch_source (alias: source). Valid playbackSource values: room, personal. Passing targetDeviceId: \"desktop\" brings the Desktop player into the room and switches its playback source.",
                    vec![
                        ex("Join desktop player into listening room and auto-play", "mutation { clientRoomAction(action: \"join\", roomId: \"r1\", targetDeviceId: \"desktop\", autoPlay: true, playbackSource: \"room\") { ok event action roomId targetDeviceId autoPlay playbackSource } }"),
                        ex("Đưa trình phát Desktop vào phòng nghe và tự phát nhạc", "mutation { clientRoomAction(action: \"join\", roomId: \"r1\", targetDeviceId: \"desktop\", autoPlay: true) { ok event action roomId targetDeviceId autoPlay } }"),
                        ex("让桌面端加入听歌房并切换播放源自动播放", "mutation { clientRoomAction(action: \"join\", roomId: \"r1\", targetDeviceId: \"desktop\", autoPlay: true) { ok event action roomId targetDeviceId autoPlay } }"),
                    ],
                    "",
                    true,
                    vec!["targetDeviceId"],
                ),
                &[
                    ("valid_values.action", "join,leave,switch_source"),
                    ("valid_values.playbackSource", "room,personal"),
                ],
            ),
            op_desc(
                "playbackStateChanged",
                ProtoOpKind::Subscription,
                SideEffectHint::SeNone,
                "Stream real-time cross-device playback snapshots, remote commands, and targeted client control events.",
                vec![
                    ex("Subscribe to cross-device playback state updates", "subscription { playbackStateChanged { event device_id target_device_id command action tab minutes value timestamp_ms } }"),
                    ex("Theo dõi thay đổi trạng thái phát nhạc giữa các thiết bị", "subscription { playbackStateChanged { event device_id target_device_id command action timestamp_ms } }"),
                    ex("订阅跨设备播放状态和控制事件", "subscription { playbackStateChanged { event device_id target_device_id command action timestamp_ms } }"),
                ],
                "",
                false,
                vec![],
            ),
        ];

        describe_ok_with_subs(
            "omni-music-sync",
            Protocol::Custom,
            "sync-v1",
            SDL,
            operations,
            vec!["PlaybackState", "PlaybackTrackSummary", "SyncEvent"],
            "Cross-device playback sync & targeted SSE client controls",
            false,
            false,
            true,
        )
    }

    async fn query(
        &self,
        request: QueryRequest,
        _scope: CallScope,
    ) -> NgcResult<BoxStream<QueryResponse>> {
        let op = strip_branch(&request.operation, "sync");
        let mut args = prost_struct_to_map(request.arguments.as_ref());
        let _meta = caller_meta_and_sanitize(&mut args)?;

        match op {
            "getPlaybackState" => {
                let snap = self
                    .handles
                    .with_playback_sync(crate::playback_sync::get_playback_state_from_state)
                    .map_err(ngc_from_domain_err)?;
                let row = match snap {
                    Some(s) => {
                        let val = serde_json::to_value(s)
                            .map_err(|e| ngc_invalid(format!("serialize error: {e}")))?;
                        Some(normalize_snapshot_json(val))
                    }
                    None => None,
                };
                ok_single_object_stream(row)
            }
            other => Err(ngc_invalid(format!("unknown sync query `{other}`"))),
        }
    }

    async fn mutate(
        &self,
        request: MutateRequest,
        _scope: CallScope,
    ) -> NgcResult<MutateResponse> {
        let op = strip_branch(&request.operation, "sync");
        let mut args = prost_struct_to_map(request.arguments.as_ref());
        let meta = caller_meta_and_sanitize(&mut args)?;

        match op {
            "publishPlaybackState" => {
                let snapshot = Self::parse_playback_snapshot(&args, &meta).map_err(ngc_invalid)?;
                if request.dry_run {
                    return mutate_dry_run_ok(json!({
                        "wouldPublish": true,
                        "deviceId": snapshot.device_id,
                        "isPlaying": snapshot.is_playing
                    }));
                }
                self.handles
                    .with_playback_sync(|st| {
                        crate::playback_sync::publish_playback_state_with_emitter(
                            st,
                            snapshot,
                            |ev, payload| self.handles.emit_event(ev, payload),
                        )
                    })
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(json!({ "ok": true }), "")
            }
            "sendRemoteCommand" => {
                let command = req_str(&args, &["command"])?;
                let from = arg_str(&args, &["fromDeviceId", "from_device_id"])
                    .or_else(|| meta.paired_device_id.clone());
                let target = arg_str(&args, &["targetDeviceId", "target_device_id"]);
                let value = arg_f64(&args, &["value"]);
                let payload = arg_val(&args, &["payload"]).cloned();
                if request.dry_run {
                    return mutate_dry_run_ok(json!({
                        "wouldSend": true,
                        "command": command,
                        "targetDeviceId": target
                    }));
                }
                self.handles
                    .with_playback_sync(|st| {
                        crate::playback_sync::send_remote_command_with_emitter(
                            st,
                            command,
                            from,
                            target,
                            value,
                            payload,
                            |ev, payload| self.handles.emit_event(ev, payload),
                        )
                    })
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(json!({ "ok": true }), "")
            }
            "clientPlaybackAction" => {
                let action = req_str(&args, &["action"])?.to_ascii_lowercase();
                let target = self
                    .resolve_client_target(&args, &meta)
                    .map_err(ngc_from_domain_err)?;

                if matches!(
                    action.as_str(),
                    "apply_preset"
                        | "apply_eq_preset"
                        | "set_band"
                        | "set_eq_band"
                        | "restore_gains"
                        | "reset_eq"
                        | "reset"
                ) {
                    let eq_action = match action.as_str() {
                        "apply_preset" | "apply_eq_preset" => "apply_preset",
                        "set_band" | "set_eq_band" => "set_band",
                        "restore_gains" => "restore_gains",
                        "reset_eq" | "reset" => "reset",
                        _ => unreachable!(),
                    };
                    let eq_target = arg_str(&args, &["preset", "target", "query"]);
                    let band = crate::connectors::arg_i64(&args, &["band"]);
                    let gain = arg_f64(&args, &["gain"]);
                    let gains = crate::connectors::arg_f32_vec(&args, &["gains"]);

                    if eq_action == "apply_preset"
                        && eq_target.as_deref().is_none_or(|s| s.trim().is_empty())
                    {
                        return Err(ngc_invalid(
                            "apply_preset requires `preset` (or `target`/`query`)",
                        ));
                    }
                    if eq_action == "set_band" {
                        if band.is_none_or(|b| !(0..10).contains(&b)) {
                            return Err(ngc_invalid("set_band requires `band` in 0..=9"));
                        }
                        if gain.is_none_or(|g| !g.is_finite()) {
                            return Err(ngc_invalid("set_band requires a finite numeric `gain`"));
                        }
                    }

                    if request.dry_run {
                        return mutate_dry_run_ok(json!({
                            "wouldEmit": "agent-audio-eq",
                            "action": eq_action,
                            "target": eq_target,
                            "targetDeviceId": target
                        }));
                    }

                    // Never mutate desktop host AudioEngine when targeting remote/web/guest clients.
                    if target.as_deref() == Some("desktop") {
                        if let Some(app) = self.handles.app_handle.as_ref() {
                            if let Some(engine) = app.try_state::<crate::audio_engine::AudioEngine>()
                            {
                                match eq_action {
                                    "set_band" => {
                                        if let (Some(b), Some(g)) = (band, gain) {
                                            if (0..10).contains(&b) {
                                                engine.set_eq_band(
                                                    b as usize,
                                                    (g as f32).clamp(-12.0, 12.0),
                                                );
                                            }
                                        }
                                    }
                                    "reset" => {
                                        for idx in 0..10 {
                                            engine.set_eq_band(idx, 0.0);
                                        }
                                    }
                                    "restore_gains" => {
                                        if let Some(ref gs) = gains {
                                            for (idx, &g) in gs.iter().enumerate().take(10) {
                                                engine.set_eq_band(idx, g.clamp(-12.0, 12.0));
                                            }
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }

                    let payload = json!({
                        "action": eq_action,
                        "target": eq_target,
                        "band": band,
                        "gain": gain,
                        "gains": gains,
                        "target_device_id": target,
                    });
                    self.handles.emit_event("agent-audio-eq", payload.clone());
                    return mutate_ok(
                        json!({
                            "ok": true,
                            "event": "agent-audio-eq",
                            "targetDeviceId": target,
                            "action": eq_action,
                            "target": eq_target,
                            "payload": payload
                        }),
                        "",
                    );
                }

                let normalized_action = match action.as_str() {
                    "volume" => "set_volume",
                    "prev" => "previous",
                    "resume" => "play",
                    other => other,
                };
                let allowed = [
                    "play",
                    "play_track",
                    "pause",
                    "stop",
                    "next",
                    "previous",
                    "seek",
                    "set_volume",
                    "mute",
                    "unmute",
                    "set_crossfade",
                    "toggle_shuffle",
                    "shuffle_on",
                    "shuffle_off",
                    "cycle_repeat",
                    "repeat_none",
                    "repeat_all",
                    "repeat_one",
                ];
                if !allowed.contains(&normalized_action) {
                    return Err(ngc_invalid(format!(
                        "unsupported clientPlaybackAction `{action}`"
                    )));
                }
                let value = arg_f64(&args, &["value"]);
                let lookup = arg_str(&args, &["query", "target"]);

                if request.dry_run {
                    return mutate_dry_run_ok(json!({
                        "wouldEmit": "agent-playback-control",
                        "action": normalized_action,
                        "targetDeviceId": target
                    }));
                }

                let payload = if let Some(q) = lookup.filter(|s| !s.trim().is_empty()) {
                    let found = self
                        .handles
                        .with_db_reader(|conn| {
                            if let Some(by_id) = crate::db::get_track_by_id(conn, &q)
                                .map_err(|e| e.to_string())?
                            {
                                return Ok(Some(by_id));
                            }
                            crate::db::search_tracks(conn, &q)
                                .map(|v| v.into_iter().next())
                                .map_err(|e| e.to_string())
                        })
                        .ok()
                        .flatten();
                    if let Some(track) = found {
                        json!({
                            "action": "play_track",
                            "track": track,
                            "target_device_id": target
                        })
                    } else {
                        json!({
                            "action": normalized_action,
                            "query": q,
                            "value": value,
                            "target_device_id": target
                        })
                    }
                } else {
                    json!({
                        "action": normalized_action,
                        "value": value,
                        "target_device_id": target
                    })
                };

                self.handles.emit_event("agent-playback-control", payload.clone());
                let mut res_payload = payload;
                if let Some(obj) = res_payload.as_object_mut() {
                    if let Some(t) = obj.remove("track") {
                        obj.insert("track".to_owned(), normalize_track_summary(t));
                    }
                }
                mutate_ok(
                    json!({
                        "ok": true,
                        "event": "agent-playback-control",
                        "targetDeviceId": target,
                        "action": normalized_action,
                        "target": res_payload.get("query").and_then(Value::as_str),
                        "payload": res_payload
                    }),
                    "",
                )
            }
            "clientQueueAction" => {
                let action = req_str(&args, &["action"])?.to_ascii_lowercase();
                let target = self
                    .resolve_client_target(&args, &meta)
                    .map_err(ngc_from_domain_err)?;

                match action.as_str() {
                    "show" | "get" | "list" => {
                        let personal = target
                            .as_deref()
                            .and_then(crate::agent::get_cached_personal_client_queue);
                        if let Some(queue) = personal {
                            let normalized_q: Vec<Value> =
                                queue.into_iter().map(normalize_track_summary).collect();
                            return mutate_ok(
                                json!({
                                    "ok": true,
                                    "scope": "personal",
                                    "targetDeviceId": target,
                                    "queue": normalized_q
                                }),
                                "",
                            );
                        }
                        if meta.permission == "write" || meta.permission == "playback" {
                            let host_q = self.handles.with_playback_sync(|st| {
                                crate::playback_sync::get_playback_state_from_state(st)
                                    .ok()
                                    .flatten()
                                    .and_then(|s| s.queue)
                                    .or_else(|| {
                                        crate::playback_sync::current_or_last_queue_from_state(st)
                                    })
                            });
                            let normalized_q: Vec<Value> = host_q
                                .unwrap_or_default()
                                .into_iter()
                                .map(normalize_track_summary)
                                .collect();
                            return mutate_ok(
                                json!({
                                    "ok": true,
                                    "scope": "host",
                                    "targetDeviceId": target,
                                    "queue": normalized_q
                                }),
                                "",
                            );
                        }
                        mutate_ok(
                            json!({
                                "ok": true,
                                "scope": "personal",
                                "targetDeviceId": target,
                                "queue": []
                            }),
                            "",
                        )
                    }
                    "clear" => {
                        if request.dry_run {
                            return mutate_dry_run_ok(json!({
                                "wouldEmit": "agent-queue-control",
                                "action": action,
                                "targetDeviceId": target
                            }));
                        }
                        let payload = json!({
                            "action": "clear",
                            "tracks": [],
                            "target_device_id": target
                        });
                        self.handles.emit_event("agent-queue-control", payload.clone());
                        mutate_ok(
                            json!({
                                "ok": true,
                                "event": "agent-queue-control",
                                "targetDeviceId": target,
                                "payload": payload
                            }),
                            "",
                        )
                    }
                    "add" | "play_next" => {
                        let mut resolved_tracks = Vec::new();
                        let ids = arg_string_vec(&args, &["trackIds", "track_ids"])
                            .unwrap_or_default();
                        if !ids.is_empty() {
                            self.handles
                                .with_db_reader(|conn| {
                                    for tid in &ids {
                                        if let Ok(Some(t)) = crate::db::get_track_by_id(conn, tid)
                                        {
                                            resolved_tracks.push(t);
                                        }
                                    }
                                    Ok(())
                                })
                                .map_err(ngc_from_domain_err)?;
                        } else if let Some(tid) = arg_str(&args, &["trackId", "track_id"]) {
                            self.handles
                                .with_db_reader(|conn| {
                                    if let Ok(Some(t)) = crate::db::get_track_by_id(conn, &tid)
                                    {
                                        resolved_tracks.push(t);
                                    }
                                    Ok(())
                                })
                                .map_err(ngc_from_domain_err)?;
                        } else if let Some(q) =
                            arg_str(&args, &["trackQuery", "track_query", "query"])
                        {
                            self.handles
                                .with_db_reader(|conn| {
                                    if let Ok(hits) = crate::db::search_tracks(conn, &q) {
                                        if let Some(first) = hits.into_iter().next() {
                                            resolved_tracks.push(first);
                                        }
                                    }
                                    Ok(())
                                })
                                .map_err(ngc_from_domain_err)?;
                        } else if let Some(items) = arg_string_vec(&args, &["tracks"]) {
                            self.handles
                                .with_db_reader(|conn| {
                                    for item in &items {
                                        let trimmed = item.trim();
                                        if trimmed.is_empty() {
                                            continue;
                                        }
                                        if let Ok(Some(by_id)) =
                                            crate::db::get_track_by_id(conn, trimmed)
                                        {
                                            resolved_tracks.push(by_id);
                                        } else if let Ok(hits) =
                                            crate::db::search_tracks(conn, trimmed)
                                        {
                                            if let Some(first) = hits.into_iter().next() {
                                                resolved_tracks.push(first);
                                            }
                                        }
                                    }
                                    Ok(())
                                })
                                .map_err(ngc_from_domain_err)?;
                        }

                        if resolved_tracks.is_empty() {
                            return Err(ngc_invalid(
                                "no matching track found in library for clientQueueAction; search tracks first or pass a valid trackId/trackQuery",
                            ));
                        }
                        if request.dry_run {
                            return mutate_dry_run_ok(json!({
                                "wouldEmit": "agent-queue-control",
                                "action": action,
                                "targetDeviceId": target
                            }));
                        }

                        let first_track = resolved_tracks.first().cloned();
                        let payload = json!({
                            "action": action,
                            "track": first_track,
                            "tracks": resolved_tracks,
                            "target_device_id": target
                        });
                        self.handles.emit_event("agent-queue-control", payload.clone());
                        let mut res_payload = payload;
                        if let Some(obj) = res_payload.as_object_mut() {
                            if let Some(t) = obj.remove("track") {
                                obj.insert("track".to_owned(), normalize_track_summary(t));
                            }
                            if let Some(Value::Array(ts)) = obj.remove("tracks") {
                                let normalized: Vec<Value> =
                                    ts.into_iter().map(normalize_track_summary).collect();
                                obj.insert("tracks".to_owned(), Value::Array(normalized));
                            }
                        }
                        mutate_ok(
                            json!({
                                "ok": true,
                                "event": "agent-queue-control",
                                "targetDeviceId": target,
                                "payload": res_payload
                            }),
                            "",
                        )
                    }
                    "remove" => {
                        let position = crate::connectors::arg_i64(&args, &["position"]);
                        let query = arg_str(&args, &["query", "trackQuery", "track_query"])
                            .filter(|s| !s.trim().is_empty());
                        if let Some(pos) = position {
                            if pos < 1 {
                                return Err(ngc_invalid(
                                    "remove `position` must be a 1-based positive integer",
                                ));
                            }
                        } else if query.is_none() {
                            return Err(ngc_invalid(
                                "remove requires a 1-based `position` or non-empty `query`",
                            ));
                        }
                        if request.dry_run {
                            return mutate_dry_run_ok(json!({
                                "wouldEmit": "agent-queue-control",
                                "action": "remove",
                                "position": position,
                                "query": query,
                                "targetDeviceId": target
                            }));
                        }
                        let payload = json!({
                            "action": "remove",
                            "position": position,
                            "query": query,
                            "target_device_id": target
                        });
                        self.handles.emit_event("agent-queue-control", payload.clone());
                        mutate_ok(
                            json!({
                                "ok": true,
                                "event": "agent-queue-control",
                                "targetDeviceId": target,
                                "payload": payload
                            }),
                            "",
                        )
                    }
                    "reorder" => {
                        let Some(from) = crate::connectors::arg_i64(&args, &["from"]).filter(|&n| n >= 1) else {
                            return Err(ngc_invalid(
                                "reorder requires 1-based positive integers `from` and `to`",
                            ));
                        };
                        let Some(to) = crate::connectors::arg_i64(&args, &["to"]).filter(|&n| n >= 1) else {
                            return Err(ngc_invalid(
                                "reorder requires 1-based positive integers `from` and `to`",
                            ));
                        };
                        if request.dry_run {
                            return mutate_dry_run_ok(json!({
                                "wouldEmit": "agent-queue-control",
                                "action": "reorder",
                                "from": from,
                                "to": to,
                                "targetDeviceId": target
                            }));
                        }
                        let payload = json!({
                            "action": "reorder",
                            "from": from,
                            "to": to,
                            "target_device_id": target
                        });
                        self.handles.emit_event("agent-queue-control", payload.clone());
                        mutate_ok(
                            json!({
                                "ok": true,
                                "event": "agent-queue-control",
                                "targetDeviceId": target,
                                "payload": payload
                            }),
                            "",
                        )
                    }
                    _ => Err(ngc_invalid(format!(
                        "unsupported clientQueueAction `{action}`"
                    ))),
                }
            }
            "clientNavigateUi" => {
                let raw_tab = req_str(&args, &["tab"])?;
                let Some(tab) = normalize_navigate_tab(&raw_tab) else {
                    return Err(ngc_invalid(format!(
                        "invalid tab `{raw_tab}`; valid tabs: home, search, library, playlists, rooms, albums, artists, favorites, eq, download, settings, lyrics, queue, shazam"
                    )));
                };
                let target = self
                    .resolve_client_target(&args, &meta)
                    .map_err(ngc_from_domain_err)?;
                if request.dry_run {
                    return mutate_dry_run_ok(json!({
                        "wouldEmit": "agent-navigate",
                        "tab": tab,
                        "targetDeviceId": target
                    }));
                }
                let payload = json!({
                    "tab": tab,
                    "target_device_id": target
                });
                self.handles.emit_event("agent-navigate", payload.clone());
                mutate_ok(
                    json!({
                        "ok": true,
                        "event": "agent-navigate",
                        "targetDeviceId": target,
                        "tab": tab
                    }),
                    "",
                )
            }
            "clientSleepTimer" => {
                let minutes = arg_f64(&args, &["minutes"]).unwrap_or(0.0).clamp(0.0, 600.0);
                let target = self
                    .resolve_client_target(&args, &meta)
                    .map_err(ngc_from_domain_err)?;
                if request.dry_run {
                    return mutate_dry_run_ok(json!({
                        "wouldEmit": "agent-sleep-timer",
                        "minutes": minutes,
                        "targetDeviceId": target
                    }));
                }
                let payload = json!({
                    "minutes": minutes,
                    "target_device_id": target
                });
                self.handles.emit_event("agent-sleep-timer", payload);
                mutate_ok(
                    json!({
                        "ok": true,
                        "event": "agent-sleep-timer",
                        "targetDeviceId": target,
                        "minutes": minutes
                    }),
                    "",
                )
            }
            "clientRoomAction" => {
                let raw_action = req_str(&args, &["action"])?.trim().to_ascii_lowercase();
                let normalized = match raw_action.as_str() {
                    "join" | "sync_joined" | "enter" => "join",
                    "leave" | "sync_left" | "exit" => "leave",
                    "switch_source" | "source" => "switch_source",
                    other => {
                        return Err(ngc_invalid(format!(
                            "unsupported clientRoomAction `{other}`; expected join, leave, or switch_source"
                        )));
                    }
                };
                let target = self
                    .resolve_client_target(&args, &meta)
                    .map_err(ngc_from_domain_err)?;
                let room_id = arg_str(&args, &["roomId", "room_id"])
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty());
                let auto_play = crate::connectors::arg_bool(&args, &["autoPlay", "auto_play"]);
                let playback_source = arg_str(&args, &["playbackSource", "playback_source"])
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty());
                let password = arg_str(&args, &["password"]).filter(|s| !s.is_empty());
                if let Some(ref pw) = password {
                    crate::secrets::register_redactor_secret(pw);
                }

                if normalized == "join" {
                    let Some(ref rid) = room_id else {
                        return Err(ngc_invalid(
                            "clientRoomAction `join` requires a non-empty `roomId`",
                        ));
                    };
                    let room_state = self.handles.room_state();
                    crate::room::verify_room_action_join_password(
                        &room_state,
                        rid,
                        target.as_deref(),
                        password.as_deref(),
                        meta.permission == "write",
                        !request.dry_run,
                    )
                    .await
                    .map_err(ngc_from_domain_err)?;
                }
                if normalized == "switch_source"
                    && !matches!(playback_source.as_deref(), Some("room" | "personal"))
                {
                    return Err(ngc_invalid(
                        "clientRoomAction `switch_source` requires `playbackSource` of `room` or `personal`",
                    ));
                }

                if request.dry_run {
                    return mutate_dry_run_ok(json!({
                        "wouldEmit": "agent-room-action",
                        "action": normalized,
                        "roomId": room_id,
                        "targetDeviceId": target,
                        "autoPlay": auto_play,
                        "playbackSource": playback_source
                    }));
                }

                let mut payload = json!({
                    "action": normalized,
                    "room_id": room_id,
                    "target_device_id": target,
                    "auto_play": auto_play,
                    "playback_source": playback_source,
                });
                if let Some(obj) = payload.as_object_mut() {
                    if target.as_deref() == Some("desktop") && meta.permission == "write" {
                        obj.insert("admin_bypass".to_owned(), Value::Bool(true));
                    }
                }
                self.handles.emit_event("agent-room-action", payload);
                mutate_ok(
                    json!({
                        "ok": true,
                        "event": "agent-room-action",
                        "action": normalized,
                        "roomId": room_id,
                        "targetDeviceId": target,
                        "autoPlay": auto_play,
                        "playbackSource": playback_source
                    }),
                    "",
                )
            }
            other => Err(ngc_invalid(format!("unknown sync mutation `{other}`"))),
        }
    }

    async fn subscribe(
        &self,
        request: SubscribeRequest,
        scope: CallScope,
    ) -> NgcResult<BoxStream<Event>> {
        let mut args = prost_struct_to_map(request.arguments.as_ref());
        let _meta = caller_meta_and_sanitize(&mut args)?;
        let op = strip_branch(&request.operation, "sync");
        if op != "playbackStateChanged" {
            return Err(ngc_invalid(format!("unknown sync subscription `{op}`")));
        }
        let rx = self.handles.subscribe_events();
        Ok(broadcast_events_stream(rx, scope.cancel, |ev_name, payload| {
            if crate::is_host_local_event(ev_name)
                || !matches!(
                    ev_name,
                    "playback-state"
                        | "playback-remote-command"
                        | "agent-audio-eq"
                        | "agent-playback-control"
                        | "agent-queue-control"
                        | "agent-device-control"
                        | "agent-navigate"
                        | "agent-sleep-timer"
                        | "agent-settings"
                        | "agent-memories-changed"
                        | "agent-chat-sessions-changed"
                        | "system-settings-changed"
                        | "agent-mini-player"
                        | "agent-tool-status"
                        | "omni-agent-turn-meta"
                        | "agent-external-chat-turn"
                        | "omni-agent-system-response"
                        | "omni-client-playback"
                        | "omni-client-queue"
                        | "omni-client-navigate"
                        | "omni-client-sleep-timer"
                )
            {
                return None;
            }
            let snapshot = if ev_name == "playback-state" {
                Some(normalize_snapshot_json(payload.clone()))
            } else {
                None
            };
            let device_id = payload
                .get("device_id")
                .or_else(|| payload.get("from_device_id"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let target_device_id = payload
                .get("target_device_id")
                .or_else(|| payload.get("targetDeviceId"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let command = payload
                .get("command")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let action = payload
                .get("action")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let tab = payload
                .get("tab")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let minutes = payload.get("minutes").and_then(Value::as_f64);
            let value = payload.get("value").and_then(Value::as_f64);
            let payload_json = if payload.is_null() {
                None
            } else {
                Some(payload.to_string())
            };
            Some(json!({
                "event": ev_name,
                "device_id": device_id,
                "target_device_id": target_device_id,
                "command": command,
                "action": action,
                "tab": tab,
                "minutes": minutes,
                "value": value,
                "snapshot": snapshot,
                "payload_json": payload_json,
                "timestamp_ms": now_unix_ms() as f64,
            }))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt as _;
    use std::time::Duration;

    #[tokio::test]
    async fn sync_subscribe_forwards_agent_chat_settings_and_device_events() {
        let dir = tempfile::TempDir::new().unwrap();
        let handles = OmniRuntimeHandles::for_test(dir.path()).unwrap();
        let conn = SyncConnector::new(Arc::clone(&handles));
        let scope = CallScope::for_test(tokio::time::Instant::now() + Duration::from_secs(5));
        let cancel = scope.cancel.clone();
        let mut stream = conn
            .subscribe(
                SubscribeRequest {
                    operation: "sync.playbackStateChanged".to_owned(),
                    ..Default::default()
                },
                scope,
            )
            .await
            .unwrap();

        handles.emit_event("audio-ended", Value::Null);
        handles.emit_event(
            "agent-tool-status",
            json!({ "session_id": "s1", "tool": "gap_query", "phase": "start" }),
        );
        handles.emit_event(
            "omni-agent-turn-meta",
            json!({ "session_id": "s1", "source": "system_one" }),
        );
        handles.emit_event(
            "agent-external-chat-turn",
            json!({ "phase": "complete", "session_id": "s1", "response": "Done" }),
        );
        handles.emit_event(
            "omni-agent-system-response",
            json!({ "role": "agent", "content": "Added to playlist", "session_id": "s1" }),
        );
        handles.emit_event(
            "agent-settings",
            json!({ "setting": "language", "value": "vi", "target_device_id": "web-1" }),
        );

        for expected in [
            "agent-tool-status",
            "omni-agent-turn-meta",
            "agent-external-chat-turn",
            "omni-agent-system-response",
            "agent-settings",
        ] {
            let ev = tokio::time::timeout(Duration::from_secs(2), stream.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let map = prost_struct_to_map(ev.payload.as_ref());
            assert_eq!(map.get("event").and_then(Value::as_str), Some(expected));
            assert!(
                map.get("payload_json").and_then(Value::as_str).is_some(),
                "expected payload_json on {expected}"
            );
        }
        cancel.cancel();
    }
}
