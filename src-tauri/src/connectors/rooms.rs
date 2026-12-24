//! `rooms` GAP Connector (`TrustTier::T0`, 35 operations including `roomEvents` subscription).
//!
//! Exposes all 33 `room_*` Collaborative & Café Listening Room v2 commands plus
//! `getRoomShareInfo`, delegating directly to `crate::room::*` with verified `OMNI_CALLER_CTX`
//! identity (`_caller_permission`, `_client_ip`, `_paired_device_id`), constant-time token checks,
//! `is_pinned` write immunity, and `@join` from `rooms_RoomPlayback.track` -> `library.getTracks`.

use std::sync::Arc;

use gap_ngc_sdk::connector::{BoxStream, CallScope, Connector, NgcResult};
use gap_proto::ngc::v1::{
    DescribeRequest, DescribeResponse, Event, MutateRequest, MutateResponse,
    OpKind as ProtoOpKind, Protocol, QueryRequest, QueryResponse, SideEffectHint, SubscribeRequest,
};
use serde_json::{Value, json};

use crate::connectors::{
    CallerMeta, OmniRuntimeHandles, arg_bool, arg_i32, arg_str, arg_string_vec,
    broadcast_events_stream, caller_meta_and_sanitize, describe_ok_with_subs, ex, mutate_dry_run_ok,
    mutate_ok, ngc_from_domain_err, ngc_invalid, now_unix_ms, ok_object_stream,
    ok_single_object_stream, op_desc, prost_struct_to_map, req_f64, req_str, strip_branch,
    with_op_annotations,
};

const SDL: &str = r#"
type RoomMeta {
    id: ID!
    name: String!
    description: String!
    visibility: String!
    has_password: Boolean!
    owner_device_id: ID!
    owner_name: String!
    cover_url: String!
    max_members: Int!
    playback_mode: String!
    created_at: Int!
    is_pinned: Boolean!
    repeat_mode: String!
    sync_volume: Boolean!
    auto_play_queue: Boolean!
    request_policy: String!
    creator_device_id: ID!
    linked_playlist_id: ID
}

type RoomMember {
    device_id: ID!
    device_name: String!
    role: String!
    joined_at: Int!
    last_seen_at: Int!
}

type RoomQueueEntry {
    id: ID!
    track_id: ID!
    position: Int!
    added_by: String!
    added_at: Int!
    requester_name: String!
    note: String!
    title: String!
    artist: String!
    duration: Int!
    cover_url: String!
    file_path: String
    source_type: String
    video_id: String
}

type RoomReportEntry {
    id: ID!
    room_id: ID!
    reporter_device_id: ID!
    reporter_name: String!
    reason: String!
    created_at: Int!
}

type RoomListEntry {
    id: ID!
    name: String!
    description: String!
    visibility: String!
    has_password: Boolean!
    owner_device_id: ID!
    owner_name: String!
    cover_url: String!
    max_members: Int!
    playback_mode: String!
    created_at: Int!
    is_pinned: Boolean!
    repeat_mode: String!
    sync_volume: Boolean!
    auto_play_queue: Boolean!
    request_policy: String!
    creator_device_id: ID!
    linked_playlist_id: ID
    member_count: Int!
    report_count: Int!
    reports: [RoomReportEntry!]!
    is_playing: Boolean!
    current_track_id: ID
    current_track_title: String
    current_track_artist: String
}

type RoomPlayback {
    trackId: ID
    current_track_note: String
    current_track_requester_name: String
    position_seconds: Float!
    is_playing: Boolean!
    volume: Float!
    queue: [RoomQueueEntry!]!
    history: [RoomQueueEntry!]!
}

type RoomRequestEntry {
    id: ID!
    room_id: ID!
    track_id: ID!
    requested_by: String!
    requester_name: String!
    note: String!
    upvotes: [String!]!
    created_at: Int!
    title: String!
    artist: String!
    duration: Int!
    cover_url: String!
}

type RoomData {
    meta: RoomMeta!
    members: [RoomMember!]!
    playback: RoomPlayback!
    requests: [RoomRequestEntry!]!
    reports: [RoomReportEntry!]!
}

type RoomShareInfo {
    baseUrl: String!
    port: Int!
    lan: Boolean!
    lanIp: String
    guestEnabled: Boolean!
    guestToken: String
}

type RoomCreateResult {
    room: RoomData!
    role: String!
    member_token: String!
    memberToken: String!
    creator_token: String!
    creatorToken: String!
    room_id: ID!
    roomId: ID!
    meta: RoomMeta!
    members: [RoomMember!]!
    playback: RoomPlayback!
    requests: [RoomRequestEntry!]!
    reports: [RoomReportEntry!]!
}

type RoomDeleteResult {
    ok: Boolean!
    dissolved_by_admin: Boolean
    reason: String
    noop: Boolean
}

type RoomJoinResult {
    role: String!
    room: RoomData!
    member_token: String!
    memberToken: String!
}

type RoomAck {
    ok: Boolean!
    noop: Boolean
    added_count: Int
    skipped_count: Int
    total_count: Int
}

type RoomPlaybackReadyResult {
    ok: Boolean!
    promoted: Boolean!
}

type RoomSetRepeatResult {
    ok: Boolean!
    repeat_mode: String!
}

type RoomQueueAddBatchResult {
    ok: Boolean!
    added_count: Int!
    skipped_count: Int
    total_count: Int
}

type RoomHeartbeatResult {
    ok: Boolean!
    member_token: String
    memberToken: String
    creator_token: String
    creatorToken: String
}

type RoomSavePlaylistResult {
    ok: Boolean!
    playlist_id: ID!
    track_count: Int!
}

type RoomRequestAddResult {
    status: String!
    track_id: ID
    request_id: ID
}

type RoomRequestVoteResult {
    ok: Boolean!
    upvotes: Int!
}

type RoomReportResult {
    ok: Boolean!
    report_id: ID!
    report_count: Int!
}

type RoomEventTrack {
    id: ID
    title: String
    artist: String
    duration: Int
    cover_url: String
    file_path: String
    source_type: String
    video_id: String
}

type RoomEventPayload {
    track: RoomEventTrack
    trackId: ID
    action: String
    target_device_id: ID
    position_seconds: Float
    is_playing: Boolean
    volume: Float
    queue: [RoomQueueEntry!]
    history: [RoomQueueEntry!]
    requests: [RoomRequestEntry!]
    meta: RoomMeta
    reports: [RoomReportEntry!]
    device_id: ID
    device_name: String
    role: String
    new_owner_device_id: ID
    new_owner_name: String
    reason: String
    room_name: String
    report_id: ID
    reporter_device_id: ID
    report_count: Int
}

type RoomEvent {
    event: String!
    roomId: ID
    room_id: ID
    device_id: ID
    role: String
    is_playing: Boolean
    position_seconds: Float
    volume: Float
    report_count: Int
    payload: RoomEventPayload!
    payload_json: String!
    timestamp_ms: Float!
}

type Query {
    roomList(deviceId: ID, device_id: ID): [RoomListEntry!]!
    roomGet(roomId: ID, room_id: ID, roomName: String, room_name: String): RoomData
    roomRequestList(roomId: ID, room_id: ID): [RoomRequestEntry!]!
    getRoomShareInfo: RoomShareInfo!
}

type Mutation {
    roomCreate(
        name: String!,
        description: String,
        visibility: String,
        password: String,
        maxMembers: Int,
        max_members: Int,
        playbackMode: String,
        playback_mode: String,
        ownerDeviceId: ID,
        owner_device_id: ID,
        ownerName: String,
        owner_name: String,
        coverUrl: String,
        cover_url: String,
        isPinned: Boolean,
        is_pinned: Boolean,
        repeatMode: String,
        repeat_mode: String,
        syncVolume: Boolean,
        sync_volume: Boolean,
        autoPlayQueue: Boolean,
        auto_play_queue: Boolean,
        requestPolicy: String,
        request_policy: String,
        linkedPlaylistId: ID,
        linked_playlist_id: ID
    ): RoomCreateResult!

    roomUpdate(
        roomId: ID,
        room_id: ID,
        name: String,
        description: String,
        visibility: String,
        password: String,
        maxMembers: Int,
        max_members: Int,
        playbackMode: String,
        playback_mode: String,
        coverUrl: String,
        cover_url: String,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String,
        isPinned: Boolean,
        is_pinned: Boolean,
        repeatMode: String,
        repeat_mode: String,
        syncVolume: Boolean,
        sync_volume: Boolean,
        autoPlayQueue: Boolean,
        auto_play_queue: Boolean,
        requestPolicy: String,
        request_policy: String,
        linkedPlaylistId: ID,
        linked_playlist_id: ID
    ): RoomMeta!

    roomDelete(
        roomId: ID,
        room_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String,
        reason: String,
        adminBypass: Boolean,
        admin_bypass: Boolean
    ): RoomDeleteResult!

    roomJoin(
        roomId: ID,
        room_id: ID,
        password: String,
        deviceName: String,
        device_name: String,
        deviceId: ID,
        device_id: ID,
        creatorToken: String,
        creator_token: String,
        adminBypass: Boolean,
        admin_bypass: Boolean
    ): RoomJoinResult!

    roomLeave(
        roomId: ID,
        room_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): RoomAck!

    roomKick(
        roomId: ID,
        room_id: ID,
        targetDeviceId: ID,
        target_device_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): RoomAck!

    roomSetRole(
        roomId: ID,
        room_id: ID,
        targetDeviceId: ID,
        target_device_id: ID,
        role: String!,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): RoomAck!

    roomPlay(
        roomId: ID,
        room_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): RoomAck!

    roomPlaybackReady(
        roomId: ID,
        room_id: ID,
        trackId: ID,
        track_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): RoomPlaybackReadyResult!

    roomPause(
        roomId: ID,
        room_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): RoomAck!

    roomSkip(
        roomId: ID,
        room_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): RoomAck!

    roomPrevious(
        roomId: ID,
        room_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): RoomAck!

    roomSeek(
        roomId: ID,
        room_id: ID,
        seconds: Float!,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): RoomAck!

    roomSetVolume(
        roomId: ID,
        room_id: ID,
        value: Float!,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): RoomAck!

    roomSetRepeat(
        roomId: ID,
        room_id: ID,
        repeatMode: String,
        repeat_mode: String,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): RoomSetRepeatResult!

    roomQueueAdd(
        roomId: ID,
        room_id: ID,
        trackId: ID,
        track_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): RoomAck!

    roomQueueAddBatch(
        roomId: ID,
        room_id: ID,
        trackIds: [ID!],
        track_ids: [ID!],
        deduplicate: Boolean,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): RoomQueueAddBatchResult!

    roomQueueRemove(
        roomId: ID,
        room_id: ID,
        position: Int!,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): RoomAck!

    roomQueueReorder(
        roomId: ID,
        room_id: ID,
        from: Int!,
        to: Int!,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): RoomAck!

    roomQueueClear(
        roomId: ID,
        room_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): RoomAck!

    roomQueueAddPlaylist(
        roomId: ID,
        room_id: ID,
        playlistId: ID,
        playlist_id: ID,
        replace: Boolean,
        deduplicate: Boolean,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): RoomAck!

    roomHeartbeat(
        roomId: ID,
        room_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String,
        agentSessionId: ID,
        agent_session_id: ID
    ): RoomHeartbeatResult!

    roomTransferOwnership(
        roomId: ID,
        room_id: ID,
        targetDeviceId: ID,
        target_device_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): RoomAck!

    roomSaveAsPlaylist(
        roomId: ID,
        room_id: ID,
        playlistName: String,
        playlist_name: String,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): RoomSavePlaylistResult!

    roomRequestAdd(
        roomId: ID,
        room_id: ID,
        trackId: ID,
        track_id: ID,
        note: String,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): RoomRequestAddResult!

    roomRequestVote(
        roomId: ID,
        room_id: ID,
        requestId: ID,
        request_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): RoomRequestVoteResult!

    roomRequestApprove(
        roomId: ID,
        room_id: ID,
        requestId: ID,
        request_id: ID,
        mode: String,
        saveToPlaylistId: ID,
        save_to_playlist_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): RoomAck!

    roomRequestReject(
        roomId: ID,
        room_id: ID,
        requestId: ID,
        request_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): RoomAck!

    roomRequestRemove(
        roomId: ID,
        room_id: ID,
        requestId: ID,
        request_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): RoomAck!

    roomReport(
        roomId: ID,
        room_id: ID,
        reason: String!,
        deviceId: ID,
        device_id: ID,
        reporterName: String,
        reporter_name: String,
        memberToken: String,
        member_token: String
    ): RoomReportResult!
}

type Subscription {
    roomEvents(roomId: ID, room_id: ID): RoomEvent!
}
"#;

pub fn compensation_map() -> std::collections::BTreeMap<String, String> {
    let mut map = std::collections::BTreeMap::new();
    map.insert("roomCreate".to_owned(), "rooms.roomDelete".to_owned());
    map.insert("roomJoin".to_owned(), "rooms.roomLeave".to_owned());
    map.insert("roomPlay".to_owned(), "rooms.roomPause".to_owned());
    map.insert("roomPause".to_owned(), "rooms.roomPlay".to_owned());
    map.insert("roomSkip".to_owned(), "rooms.roomPrevious".to_owned());
    map.insert("roomPrevious".to_owned(), "rooms.roomSkip".to_owned());
    map.insert("roomQueueAdd".to_owned(), "rooms.roomQueueRemove".to_owned());
    map.insert("roomRequestAdd".to_owned(), "rooms.roomRequestRemove".to_owned());
    map
}

pub struct RoomsConnector {
    handles: Arc<OmniRuntimeHandles>,
}

impl RoomsConnector {
    #[must_use]
    pub fn new(handles: Arc<OmniRuntimeHandles>) -> Self {
        Self { handles }
    }

    fn resolve_device_id(
        args: &serde_json::Map<String, Value>,
        meta: &CallerMeta,
    ) -> Option<String> {
        arg_str(args, &["deviceId", "device_id"])
            .or_else(|| {
                Self::comp_meta(args).and_then(|c| arg_str(&c, &["deviceId", "device_id"]))
            })
            .or_else(|| {
                Self::orig_args(args).and_then(|o| arg_str(o, &["deviceId", "device_id"]))
            })
            .or_else(|| meta.paired_device_id.clone())
    }

    fn comp_meta(args: &serde_json::Map<String, Value>) -> Option<serde_json::Map<String, Value>> {
        arg_str(args, &["compensationToken", "compensation_token"]).and_then(|tok| {
            tok.strip_prefix("roomcomp:")
                .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                .and_then(|v| v.as_object().cloned())
        })
    }

    fn orig_args(args: &serde_json::Map<String, Value>) -> Option<&serde_json::Map<String, Value>> {
        args.get("originalArguments").and_then(Value::as_object)
    }

    fn is_noop_comp(args: &serde_json::Map<String, Value>) -> bool {
        arg_str(args, &["compensationToken", "compensation_token"]).as_deref() == Some("noop")
    }

    fn resolve_comp_room_id(
        args: &serde_json::Map<String, Value>,
    ) -> Result<String, gap_core::error::NgcErrorInfo> {
        arg_str(args, &["roomId", "room_id"])
            .or_else(|| Self::comp_meta(args).and_then(|c| arg_str(&c, &["roomId", "room_id"])))
            .or_else(|| Self::orig_args(args).and_then(|o| arg_str(o, &["roomId", "room_id"])))
            .ok_or_else(|| ngc_invalid("missing required string argument: roomId"))
    }

    fn resolve_comp_member_token(
        args: &serde_json::Map<String, Value>,
    ) -> Option<String> {
        arg_str(args, &["memberToken", "member_token"])
            .or_else(|| {
                Self::comp_meta(args).and_then(|c| arg_str(&c, &["memberToken", "member_token"]))
            })
            .or_else(|| {
                Self::orig_args(args).and_then(|o| arg_str(o, &["memberToken", "member_token"]))
            })
    }

    fn room_members_to_vec(
        members: &std::collections::HashMap<String, crate::room::RoomMember>,
    ) -> Result<Value, String> {
        let mut list: Vec<&crate::room::RoomMember> = members.values().collect();
        list.sort_by(|a, b| {
            a.joined_at
                .cmp(&b.joined_at)
                .then_with(|| a.device_id.cmp(&b.device_id))
        });
        serde_json::to_value(list).map_err(|e| e.to_string())
    }

    fn room_playback_to_row(playback: &crate::room::RoomPlayback) -> Result<Value, String> {
        let track_id = playback
            .track
            .as_ref()
            .and_then(|t| t.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let current_track_note = playback
            .track
            .as_ref()
            .and_then(|t| t.get("note"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let current_track_requester_name = playback
            .track
            .as_ref()
            .and_then(|t| t.get("requester_name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let queue_val = serde_json::to_value(&playback.queue).map_err(|e| e.to_string())?;
        let history_val = serde_json::to_value(&playback.history).map_err(|e| e.to_string())?;
        Ok(json!({
            "trackId": track_id,
            "current_track_note": current_track_note,
            "current_track_requester_name": current_track_requester_name,
            "position_seconds": playback.position_seconds,
            "is_playing": playback.is_playing,
            "volume": playback.volume,
            "queue": queue_val,
            "history": history_val
        }))
    }

    fn room_data_to_row(data: crate::room::RoomData) -> Result<Value, String> {
        let playback_val = Self::room_playback_to_row(&data.playback)?;
        let meta_val = serde_json::to_value(&data.meta).map_err(|e| e.to_string())?;
        let members_val = Self::room_members_to_vec(&data.members)?;
        let requests_val = serde_json::to_value(&data.requests).map_err(|e| e.to_string())?;
        let reports_val = serde_json::to_value(&data.reports).map_err(|e| e.to_string())?;

        Ok(json!({
            "meta": meta_val,
            "members": members_val,
            "playback": playback_val,
            "requests": requests_val,
            "reports": reports_val
        }))
    }

    fn normalize_room_json_members(room_val: Option<&mut Value>) {
        let Some(room_obj) = room_val.and_then(Value::as_object_mut) else {
            return;
        };
        let Some(Value::Object(members_map)) = room_obj.get("members").cloned() else {
            return;
        };
        let mut entries: Vec<Value> = members_map.into_values().collect();
        entries.sort_by(|a, b| {
            let ja = a.get("joined_at").and_then(Value::as_i64).unwrap_or(0);
            let jb = b.get("joined_at").and_then(Value::as_i64).unwrap_or(0);
            let da = a.get("device_id").and_then(Value::as_str).unwrap_or("");
            let db = b.get("device_id").and_then(Value::as_str).unwrap_or("");
            ja.cmp(&jb).then_with(|| da.cmp(db))
        });
        room_obj.insert("members".to_owned(), Value::Array(entries));
    }

    fn normalize_room_json_playback(room_val: Option<&mut Value>) {
        let Some(pb) = room_val
            .and_then(Value::as_object_mut)
            .and_then(|r| r.get_mut("playback"))
            .and_then(Value::as_object_mut)
        else {
            return;
        };
        let removed_track = pb.remove("track");
        let track_id = removed_track
            .as_ref()
            .and_then(|t| t.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let current_track_note = removed_track
            .as_ref()
            .and_then(|t| t.get("note"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let current_track_requester_name = removed_track
            .as_ref()
            .and_then(|t| t.get("requester_name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        pb.insert(
            "trackId".to_owned(),
            track_id.map(Value::String).unwrap_or(Value::Null),
        );
        pb.insert(
            "current_track_note".to_owned(),
            current_track_note.map(Value::String).unwrap_or(Value::Null),
        );
        pb.insert(
            "current_track_requester_name".to_owned(),
            current_track_requester_name
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
    }
}

impl Connector for RoomsConnector {
    async fn describe(
        &self,
        _request: DescribeRequest,
        _scope: CallScope,
    ) -> NgcResult<DescribeResponse> {
        let operations = vec![
            op_desc("roomList", ProtoOpKind::Query, SideEffectHint::SeNone, "List active Collaborative & Cafe listening rooms including current playback status (is_playing, current_track_id, current_track_title, current_track_artist).", vec![
                ex("List listening rooms with now-playing summary", "query { roomList { id name member_count is_pinned is_playing current_track_id current_track_title current_track_artist } }"),
                ex("Liệt kê các phòng nghe nhạc và bài đang phát", "query { roomList { id name member_count is_playing current_track_title current_track_artist } }"),
                ex("列出所有活跃音乐房间及当前播放歌曲", "query { roomList { id name member_count is_playing current_track_title current_track_artist } }"),
            ], "", false, vec!["id"]),
            op_desc("roomGet", ProtoOpKind::Query, SideEffectHint::SeNone, "Get full room state by roomId or case-insensitive roomName, including members, playback (with hydrated @join track, current_track_note, current_track_requester_name), queue notes, and requests.", vec![
                ex("Get room details and current playing track by roomName", "query { roomGet(roomName: \"Cosmos Station\") { meta { id name } playback { is_playing trackId current_track_note current_track_requester_name track { id title artist } queue { title artist requester_name note } } } }"),
                ex("Xem chi tiết phòng nghe nhạc và lời nhắn bài hát theo tên hoặc ID", "query { roomGet(roomName: \"Cosmos Station\") { meta { name } playback { is_playing current_track_note current_track_requester_name track { title artist } } } }"),
                ex("按房间ID或名称获取房间详情、正在播放的歌曲与点歌留言", "query { roomGet(roomName: \"Cosmos Station\") { meta { name } playback { is_playing current_track_note current_track_requester_name track { title artist } } } }"),
            ], "", false, vec!["roomId", "roomName"]),
            op_desc("roomRequestList", ProtoOpKind::Query, SideEffectHint::SeNone, "List pending song requests in a listening room.", vec![
                ex("List song requests in a room", "query { roomRequestList(roomId: \"r1\") { id track_id title upvotes } }"),
                ex("Xem danh sách yêu cầu bài hát trong phòng", "query { roomRequestList(roomId: \"r1\") { id title } }"),
                ex("查看房间点歌请求列表", "query { roomRequestList(roomId: \"r1\") { id title } }"),
            ], "", false, vec!["roomId"]),
            op_desc("getRoomShareInfo", ProtoOpKind::Query, SideEffectHint::SeNone, "Get Cafe QR URL, guest token, and LAN sharing endpoints.", vec![
                ex("Get room share QR link and guest token", "query { getRoomShareInfo { baseUrl port lan guestEnabled guestToken } }"),
                ex("Lấy link chia sẻ và mã khách mời quán cafe", "query { getRoomShareInfo { baseUrl guestEnabled guestToken } }"),
                ex("获取房间分享二维码链接与访客令牌", "query { getRoomShareInfo { baseUrl guestEnabled guestToken } }"),
            ], "", false, vec![]),
            op_desc("roomCreate", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Create a collaborative or Cafe listening room.", vec![
                ex("Create a new listening room", "mutation { roomCreate(name: \"Chill Cafe\") { roomId member_token room { meta { id name } } } }"),
                ex("Tạo phòng nghe nhạc mới", "mutation { roomCreate(name: \"Phòng Chill\") { roomId member_token room { meta { id name } } } }"),
                ex("创建新的协作听歌房间", "mutation { roomCreate(name: \"Chill Room\") { roomId member_token room { meta { id name } } } }"),
            ], "rooms.roomDelete", true, vec!["name"]),
            with_op_annotations(
                op_desc("roomUpdate", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Update room settings (admin only; is_pinned locked to write callers). visibility: public|private, playbackMode: sync|jukebox, requestPolicy: approval|auto|off, repeatMode: off|all|one.", vec![
                    ex("Update room name or playback mode", "mutation { roomUpdate(roomId: \"r1\", playbackMode: \"jukebox\") { id name } }"),
                    ex("Cập nhật cài đặt phòng", "mutation { roomUpdate(roomId: \"r1\", name: \"New Name\") { id } }"),
                    ex("更新房间设置", "mutation { roomUpdate(roomId: \"r1\", name: \"New Name\") { id } }"),
                ], "", true, vec!["roomId"]),
                &[
                    ("valid_values.visibility", "public,private"),
                    ("valid_values.playbackMode", "sync,jukebox"),
                    ("valid_values.requestPolicy", "approval,auto,off"),
                    ("valid_values.repeatMode", "off,all,one"),
                ],
            ),
            op_desc("roomDelete", ProtoOpKind::Mutation, SideEffectHint::SeIrreversible, "Delete a listening room (owner or write admin bypass).", vec![
                ex("Delete a listening room", "mutation { roomDelete(roomId: \"r1\") { ok dissolved_by_admin reason } }"),
                ex("Xoá phòng nghe nhạc", "mutation { roomDelete(roomId: \"r1\") { ok } }"),
                ex("删除音乐房间", "mutation { roomDelete(roomId: \"r1\") { ok } }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomJoin", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Join a listening room and receive member_token.", vec![
                ex("Join a listening room", "mutation { roomJoin(roomId: \"r1\", deviceId: \"web-1\") { role member_token room { meta { id name } } } }"),
                ex("Tham gia phòng nghe nhạc", "mutation { roomJoin(roomId: \"r1\", deviceId: \"web-1\") { role member_token } }"),
                ex("加入音乐房间", "mutation { roomJoin(roomId: \"r1\", deviceId: \"web-1\") { role member_token } }"),
            ], "rooms.roomLeave", true, vec!["roomId"]),
            with_op_annotations(
                op_desc("roomLeave", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Leave a listening room with automatic host succession. Behavior note (pause_empty_room): when the last active member leaves or heartbeat expires (~90s), room playback automatically pauses while keeping the current track and queue intact.", vec![
                    ex("Leave a listening room", "mutation { roomLeave(roomId: \"r1\", deviceId: \"web-1\", memberToken: \"tok\") { ok } }"),
                    ex("Rời khỏi phòng nghe nhạc", "mutation { roomLeave(roomId: \"r1\", deviceId: \"web-1\", memberToken: \"tok\") { ok } }"),
                    ex("离开音乐房间", "mutation { roomLeave(roomId: \"r1\", deviceId: \"web-1\", memberToken: \"tok\") { ok } }"),
                ], "", true, vec!["roomId"]),
                &[(
                    "behavior_note",
                    "pause_empty_room: leaving as the last active member (or heartbeat timeout) auto-pauses room playback while preserving track & queue",
                )],
            ),
            op_desc("roomKick", ProtoOpKind::Mutation, SideEffectHint::SeIrreversible, "Kick a participant from a listening room (owner only).", vec![
                ex("Kick a member from the room", "mutation { roomKick(roomId: \"r1\", targetDeviceId: \"bad-1\") { ok } }"),
                ex("Mời thành viên ra khỏi phòng", "mutation { roomKick(roomId: \"r1\", targetDeviceId: \"bad-1\") { ok } }"),
                ex("将成员踢出房间", "mutation { roomKick(roomId: \"r1\", targetDeviceId: \"bad-1\") { ok } }"),
            ], "", true, vec!["roomId"]),
            with_op_annotations(
                op_desc("roomSetRole", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Promote or demote a member role (dj or listener).", vec![
                    ex("Promote a member to DJ role", "mutation { roomSetRole(roomId: \"r1\", targetDeviceId: \"web-1\", role: \"dj\") { ok } }"),
                    ex("Cấp quyền DJ cho thành viên phòng", "mutation { roomSetRole(roomId: \"r1\", targetDeviceId: \"web-1\", role: \"dj\") { ok } }"),
                    ex("设置房间成员角色为DJ", "mutation { roomSetRole(roomId: \"r1\", targetDeviceId: \"web-1\", role: \"dj\") { ok } }"),
                ], "", true, vec!["roomId"]),
                &[("valid_values.role", "dj,listener")],
            ),
            op_desc("roomPlay", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Start or resume synchronized room playback.", vec![
                ex("Start room playback", "mutation { roomPlay(roomId: \"r1\") { ok } }"),
                ex("Phát nhạc trong phòng", "mutation { roomPlay(roomId: \"r1\") { ok } }"),
                ex("开始播放房间音乐", "mutation { roomPlay(roomId: \"r1\") { ok } }"),
            ], "rooms.roomPause", true, vec!["roomId"]),
            op_desc("roomPlaybackReady", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Signal synchronized room playback buffer ready.", vec![
                ex("Report room track buffer ready", "mutation { roomPlaybackReady(roomId: \"r1\", deviceId: \"web-1\", memberToken: \"tok\") { ok promoted } }"),
                ex("Báo thiết bị sẵn sàng đồng bộ nhạc phòng", "mutation { roomPlaybackReady(roomId: \"r1\", deviceId: \"web-1\", memberToken: \"tok\") { ok promoted } }"),
                ex("通知房间播放缓冲已就绪", "mutation { roomPlaybackReady(roomId: \"r1\", deviceId: \"web-1\", memberToken: \"tok\") { ok promoted } }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomPause", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Pause synchronized room playback.", vec![
                ex("Pause room playback", "mutation { roomPause(roomId: \"r1\") { ok } }"),
                ex("Tạm dừng nhạc trong phòng", "mutation { roomPause(roomId: \"r1\") { ok } }"),
                ex("暂停房间播放", "mutation { roomPause(roomId: \"r1\") { ok } }"),
            ], "rooms.roomPlay", true, vec!["roomId"]),
            op_desc("roomSkip", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Skip to next track in room queue.", vec![
                ex("Skip to next song in room", "mutation { roomSkip(roomId: \"r1\") { ok } }"),
                ex("Chuyển bài tiếp theo trong phòng", "mutation { roomSkip(roomId: \"r1\") { ok } }"),
                ex("切到房间下一首歌", "mutation { roomSkip(roomId: \"r1\") { ok } }"),
            ], "rooms.roomPrevious", true, vec!["roomId"]),
            op_desc("roomPrevious", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Go back to previous song in room history.", vec![
                ex("Play previous song in room", "mutation { roomPrevious(roomId: \"r1\") { ok } }"),
                ex("Quay lại bài trước trong phòng", "mutation { roomPrevious(roomId: \"r1\") { ok } }"),
                ex("播放房间上一首歌曲", "mutation { roomPrevious(roomId: \"r1\") { ok } }"),
            ], "rooms.roomSkip", true, vec!["roomId"]),
            op_desc("roomSeek", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Seek synchronized room playback position in seconds.", vec![
                ex("Seek room playback position", "mutation { roomSeek(roomId: \"r1\", seconds: 42.0) { ok } }"),
                ex("Tua vị trí phát nhạc phòng", "mutation { roomSeek(roomId: \"r1\", seconds: 42.0) { ok } }"),
                ex("跳转房间播放进度", "mutation { roomSeek(roomId: \"r1\", seconds: 42.0) { ok } }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomSetVolume", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Set synchronized room volume.", vec![
                ex("Set room volume", "mutation { roomSetVolume(roomId: \"r1\", value: 0.8) { ok } }"),
                ex("Chỉnh âm lượng phòng", "mutation { roomSetVolume(roomId: \"r1\", value: 0.8) { ok } }"),
                ex("调节房间音量", "mutation { roomSetVolume(roomId: \"r1\", value: 0.8) { ok } }"),
            ], "", true, vec!["roomId"]),
            with_op_annotations(
                op_desc("roomSetRepeat", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Set room repeat mode (off, all, one).", vec![
                    ex("Set room repeat mode", "mutation { roomSetRepeat(roomId: \"r1\", repeatMode: \"all\") { ok repeat_mode } }"),
                    ex("Chỉnh chế độ lặp lại của phòng", "mutation { roomSetRepeat(roomId: \"r1\", repeatMode: \"all\") { ok repeat_mode } }"),
                    ex("设置房间循环播放模式", "mutation { roomSetRepeat(roomId: \"r1\", repeatMode: \"all\") { ok repeat_mode } }"),
                ], "", true, vec!["roomId"]),
                &[("valid_values.repeatMode", "off,all,one")],
            ),
            op_desc("roomQueueAdd", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Append a track to the room queue.", vec![
                ex("Add a track to room queue", "mutation { roomQueueAdd(roomId: \"r1\", trackId: \"t1\") { ok } }"),
                ex("Thêm bài hát vào hàng đợi phòng", "mutation { roomQueueAdd(roomId: \"r1\", trackId: \"t1\") { ok } }"),
                ex("添加歌曲到房间队列", "mutation { roomQueueAdd(roomId: \"r1\", trackId: \"t1\") { ok } }"),
            ], "rooms.roomQueueRemove", true, vec!["roomId"]),
            op_desc("roomQueueAddBatch", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Batch append multiple tracks to room queue, automatically skipping tracks already playing or queued unless `deduplicate: false`.", vec![
                ex("Add multiple tracks to room queue without duplicates", "mutation { roomQueueAddBatch(roomId: \"r1\", trackIds: [\"t1\", \"t2\"]) { ok added_count skipped_count total_count } }"),
                ex("Thêm nhiều bài hát vào hàng đợi phòng không trùng lặp", "mutation { roomQueueAddBatch(roomId: \"r1\", trackIds: [\"t1\", \"t2\"]) { ok added_count skipped_count total_count } }"),
                ex("批量添加歌曲到房间队列（自动去重）", "mutation { roomQueueAddBatch(roomId: \"r1\", trackIds: [\"t1\", \"t2\"]) { ok added_count skipped_count total_count } }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomQueueRemove", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Remove a track at queue index from room queue.", vec![
                ex("Remove item from room queue", "mutation { roomQueueRemove(roomId: \"r1\", position: 0) { ok } }"),
                ex("Xoá bài khỏi hàng đợi phòng", "mutation { roomQueueRemove(roomId: \"r1\", position: 0) { ok } }"),
                ex("从房间队列移除歌曲", "mutation { roomQueueRemove(roomId: \"r1\", position: 0) { ok } }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomQueueReorder", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Reorder a track in the room queue.", vec![
                ex("Reorder room queue items", "mutation { roomQueueReorder(roomId: \"r1\", from: 0, to: 1) { ok } }"),
                ex("Sắp xếp lại hàng đợi phòng", "mutation { roomQueueReorder(roomId: \"r1\", from: 0, to: 1) { ok } }"),
                ex("调整房间队列顺序", "mutation { roomQueueReorder(roomId: \"r1\", from: 0, to: 1) { ok } }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomQueueClear", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Clear all queued tracks in room.", vec![
                ex("Clear room queue", "mutation { roomQueueClear(roomId: \"r1\") { ok } }"),
                ex("Xoá sạch hàng đợi phòng", "mutation { roomQueueClear(roomId: \"r1\") { ok } }"),
                ex("清空房间队列", "mutation { roomQueueClear(roomId: \"r1\") { ok } }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomQueueAddPlaylist", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Append tracks from a local playlist into room queue, automatically skipping tracks already playing or queued. Pass `replace: true` to clear existing queued tracks first, or `deduplicate: false` to allow duplicates.", vec![
                ex("Load playlist tracks into room queue without duplicates", "mutation { roomQueueAddPlaylist(roomId: \"r1\", playlistId: \"p1\") { ok added_count skipped_count total_count } }"),
                ex("Thêm toàn bộ playlist vào hàng đợi phòng tự loại trùng", "mutation { roomQueueAddPlaylist(roomId: \"r1\", playlistId: \"p1\") { ok added_count skipped_count total_count } }"),
                ex("将播放列表加入房间队列（自动去重，支持 replace）", "mutation { roomQueueAddPlaylist(roomId: \"r1\", playlistId: \"p1\") { ok added_count skipped_count total_count } }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomHeartbeat", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Keep member presence alive inside a room (25s interval, 90s timeout).", vec![
                ex("Send room presence heartbeat", "mutation { roomHeartbeat(roomId: \"r1\", deviceId: \"web-1\", memberToken: \"tok\") { ok } }"),
                ex("Gửi tín hiệu giữ kết nối phòng", "mutation { roomHeartbeat(roomId: \"r1\", deviceId: \"web-1\", memberToken: \"tok\") { ok } }"),
                ex("发送房间心跳保持在线", "mutation { roomHeartbeat(roomId: \"r1\", deviceId: \"web-1\", memberToken: \"tok\") { ok } }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomTransferOwnership", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Transfer room owner role to another member.", vec![
                ex("Transfer room host role", "mutation { roomTransferOwnership(roomId: \"r1\", targetDeviceId: \"web-2\") { ok } }"),
                ex("Chuyển quyền chủ phòng cho người khác", "mutation { roomTransferOwnership(roomId: \"r1\", targetDeviceId: \"web-2\") { ok } }"),
                ex("转让房间房主权限", "mutation { roomTransferOwnership(roomId: \"r1\", targetDeviceId: \"web-2\") { ok } }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomSaveAsPlaylist", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Save room queue and history as a permanent local playlist (write-only).", vec![
                ex("Save room songs as playlist", "mutation { roomSaveAsPlaylist(roomId: \"r1\", playlistName: \"Room Mix\") { ok playlist_id track_count } }"),
                ex("Lưu danh sách nhạc phòng thành playlist", "mutation { roomSaveAsPlaylist(roomId: \"r1\", playlistName: \"Room Mix\") { ok playlist_id } }"),
                ex("将房间歌单保存为本地播放列表", "mutation { roomSaveAsPlaylist(roomId: \"r1\", playlistName: \"Room Mix\") { ok playlist_id } }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomRequestAdd", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Submit a listener song request in a Cafe listening room.", vec![
                ex("Request a song in a room", "mutation { roomRequestAdd(roomId: \"r1\", trackId: \"t1\", deviceId: \"guest-1\", memberToken: \"tok\") { status request_id track_id } }"),
                ex("Yêu cầu bài hát trong phòng cafe", "mutation { roomRequestAdd(roomId: \"r1\", trackId: \"t1\", deviceId: \"guest-1\", memberToken: \"tok\") { status request_id } }"),
                ex("在房间内点歌", "mutation { roomRequestAdd(roomId: \"r1\", trackId: \"t1\", deviceId: \"guest-1\", memberToken: \"tok\") { status request_id } }"),
            ], "rooms.roomRequestRemove", true, vec!["roomId"]),
            op_desc("roomRequestVote", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Toggle upvote on a pending room song request.", vec![
                ex("Vote for a song request", "mutation { roomRequestVote(roomId: \"r1\", requestId: \"req1\", deviceId: \"guest-1\", memberToken: \"tok\") { ok upvotes } }"),
                ex("Bình chọn cho bài hát yêu cầu", "mutation { roomRequestVote(roomId: \"r1\", requestId: \"req1\", deviceId: \"guest-1\", memberToken: \"tok\") { ok upvotes } }"),
                ex("为房间点歌请求投票", "mutation { roomRequestVote(roomId: \"r1\", requestId: \"req1\", deviceId: \"guest-1\", memberToken: \"tok\") { ok upvotes } }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomRequestApprove", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Approve a song request and play next or append to room queue (DJ/owner).", vec![
                ex("Approve a song request", "mutation { roomRequestApprove(roomId: \"r1\", requestId: \"req1\") { ok } }"),
                ex("Duyệt yêu cầu bài hát trong phòng", "mutation { roomRequestApprove(roomId: \"r1\", requestId: \"req1\") { ok } }"),
                ex("批准房间点歌请求", "mutation { roomRequestApprove(roomId: \"r1\", requestId: \"req1\") { ok } }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomRequestReject", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Reject and dismiss a pending song request (DJ/owner).", vec![
                ex("Reject a song request", "mutation { roomRequestReject(roomId: \"r1\", requestId: \"req1\") { ok } }"),
                ex("Từ chối yêu cầu bài hát", "mutation { roomRequestReject(roomId: \"r1\", requestId: \"req1\") { ok } }"),
                ex("拒绝房间点歌请求", "mutation { roomRequestReject(roomId: \"r1\", requestId: \"req1\") { ok } }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomRequestRemove", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Withdraw your own pending song request.", vec![
                ex("Remove own song request", "mutation { roomRequestRemove(roomId: \"r1\", requestId: \"req1\", deviceId: \"guest-1\", memberToken: \"tok\") { ok } }"),
                ex("Huỷ yêu cầu bài hát của bản thân", "mutation { roomRequestRemove(roomId: \"r1\", requestId: \"req1\", deviceId: \"guest-1\", memberToken: \"tok\") { ok } }"),
                ex("撤回自己的点歌请求", "mutation { roomRequestRemove(roomId: \"r1\", requestId: \"req1\", deviceId: \"guest-1\", memberToken: \"tok\") { ok } }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomReport", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Report inappropriate room behavior or content to host admin.", vec![
                ex("Report a room issue", "mutation { roomReport(roomId: \"r1\", reason: \"spam\", deviceId: \"guest-1\", memberToken: \"tok\") { ok report_id report_count } }"),
                ex("Báo cáo vi phạm trong phòng nghe nhạc", "mutation { roomReport(roomId: \"r1\", reason: \"spam\", deviceId: \"guest-1\", memberToken: \"tok\") { ok report_id } }"),
                ex("举报房间违规内容", "mutation { roomReport(roomId: \"r1\", reason: \"spam\", deviceId: \"guest-1\", memberToken: \"tok\") { ok report_id } }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomEvents", ProtoOpKind::Subscription, SideEffectHint::SeNone, "Stream real-time room state, queue, member, request, and moderation events.", vec![
                ex("Subscribe to live room events", "subscription { roomEvents(roomId: \"r1\") { event roomId payload { is_playing device_id role } payload_json timestamp_ms } }"),
                ex("Theo dõi sự kiện phòng nghe nhạc theo thời gian thực", "subscription { roomEvents { event roomId payload_json timestamp_ms } }"),
                ex("实时订阅房间播放与成员变更事件", "subscription { roomEvents { event roomId payload_json timestamp_ms } }"),
            ], "", false, vec!["roomId"]),
        ];

        describe_ok_with_subs(
            "omni-music-rooms",
            Protocol::Custom,
            "rooms-v2",
            SDL,
            operations,
            vec![
                "RoomData",
                "RoomMeta",
                "RoomMember",
                "RoomPlayback",
                "RoomQueueEntry",
                "RoomRequestEntry",
                "RoomReportEntry",
                "RoomShareInfo",
                "RoomEvent",
            ],
            "Collaborative & Cafe Listening Rooms v2",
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
        let op = strip_branch(&request.operation, "rooms");
        let mut args = prost_struct_to_map(request.arguments.as_ref());
        let meta = caller_meta_and_sanitize(&mut args)?;
        let room_state = self.handles.room_state();

        match op {
            "roomList" => {
                let device_id = Self::resolve_device_id(&args, &meta);
                let entries = crate::room::room_list_from_state(&room_state, device_id)
                    .map_err(ngc_from_domain_err)?;
                let rows = entries
                    .into_iter()
                    .map(|e| {
                        serde_json::to_value(e)
                            .map_err(|err| ngc_invalid(format!("serialize error: {err}")))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                ok_object_stream(rows)
            }
            "roomGet" => {
                let room_id = arg_str(&args, &["roomId", "room_id"]);
                let room_name = arg_str(&args, &["roomName", "room_name"]);
                let result = if let Some(rid) = room_id.filter(|s| !s.trim().is_empty()) {
                    crate::room::room_get_from_state(&room_state, rid)
                } else if let Some(rname) = room_name.filter(|s| !s.trim().is_empty()) {
                    crate::room::room_get_by_name_from_state(&room_state, &rname)
                } else {
                    return Err(ngc_invalid(
                        "roomGet requires `roomId` or `roomName`".to_owned(),
                    ));
                };
                match result {
                    Ok(data) => {
                        let row = Self::room_data_to_row(data).map_err(ngc_invalid)?;
                        ok_single_object_stream(Some(row))
                    }
                    Err(e) if e == "Room not found" => ok_single_object_stream(None),
                    Err(e) => Err(ngc_from_domain_err(e)),
                }
            }
            "roomRequestList" => {
                let room_id = req_str(&args, &["roomId", "room_id"])?;
                let list = crate::room::room_request_list_from_state(&room_state, room_id)
                    .map_err(ngc_from_domain_err)?;
                let rows = list
                    .into_iter()
                    .map(|r| {
                        serde_json::to_value(r)
                            .map_err(|err| ngc_invalid(format!("serialize error: {err}")))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                ok_object_stream(rows)
            }
            "getRoomShareInfo" => {
                let handle = self
                    .handles
                    .server_handle_clone()
                    .ok_or_else(|| ngc_from_domain_err("HTTP server not active".to_owned()))?;
                let guest_enabled =
                    crate::app_settings::guest_access_enabled_in_dir(&self.handles.app_data_dir());
                let info = crate::server::get_room_share_info_svc(guest_enabled, &handle);
                ok_single_object_stream(Some(info))
            }
            other => Err(ngc_invalid(format!("unknown rooms query `{other}`"))),
        }
    }

    async fn mutate(
        &self,
        request: MutateRequest,
        _scope: CallScope,
    ) -> NgcResult<MutateResponse> {
        let op = strip_branch(&request.operation, "rooms");
        let mut args = prost_struct_to_map(request.arguments.as_ref());
        let meta = caller_meta_and_sanitize(&mut args)?;
        let room_state = self.handles.room_state();
        let caller_perm = meta.room_caller_perm.clone();
        let dev_id = Self::resolve_device_id(&args, &meta);
        let member_token =
            Self::resolve_comp_member_token(&args).or_else(|| meta.room_member_token.clone());

        if request.dry_run {
            let room_id = arg_str(&args, &["roomId", "room_id"]);
            return mutate_dry_run_ok(json!({
                "wouldExecute": op,
                "roomId": room_id,
                "deviceId": dev_id
            }));
        }

        match op {
            "roomCreate" => {
                let name = req_str(&args, &["name"])?;
                let owner_device_id =
                    arg_str(&args, &["ownerDeviceId", "owner_device_id"]).or(dev_id);
                let out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_create_ctx(
                            ctx,
                            &room_state,
                            name,
                            arg_str(&args, &["description"]),
                            arg_str(&args, &["visibility"]),
                            arg_str(&args, &["password"]),
                            arg_i32(&args, &["maxMembers", "max_members"]),
                            arg_str(&args, &["playbackMode", "playback_mode"]),
                            owner_device_id,
                            arg_str(&args, &["ownerName", "owner_name"]),
                            arg_str(&args, &["coverUrl", "cover_url"]),
                            arg_bool(&args, &["isPinned", "is_pinned"]),
                            arg_str(&args, &["repeatMode", "repeat_mode"]),
                            arg_bool(&args, &["syncVolume", "sync_volume"]),
                            arg_bool(&args, &["autoPlayQueue", "auto_play_queue"]),
                            arg_str(&args, &["requestPolicy", "request_policy"]),
                            arg_str(&args, &["linkedPlaylistId", "linked_playlist_id"]),
                            caller_perm,
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                let comp_tok = format!(
                    "roomcomp:{}",
                    json!({
                        "roomId": out.room_id,
                        "memberToken": out.member_token,
                        "deviceId": out.meta.owner_device_id,
                    })
                );
                let room_val = Self::room_data_to_row(out.room).map_err(ngc_invalid)?;
                let playback_val =
                    Self::room_playback_to_row(&out.playback).map_err(ngc_invalid)?;
                let meta_val =
                    serde_json::to_value(&out.meta).map_err(|e| ngc_invalid(e.to_string()))?;
                let members_val = Self::room_members_to_vec(&out.members).map_err(ngc_invalid)?;
                let requests_val =
                    serde_json::to_value(&out.requests).map_err(|e| ngc_invalid(e.to_string()))?;
                let reports_val =
                    serde_json::to_value(&out.reports).map_err(|e| ngc_invalid(e.to_string()))?;
                mutate_ok(
                    json!({
                        "room": room_val,
                        "role": out.role,
                        "member_token": out.member_token,
                        "memberToken": out.memberToken,
                        "creator_token": out.creator_token,
                        "creatorToken": out.creatorToken,
                        "room_id": out.room_id,
                        "roomId": out.roomId,
                        "meta": meta_val,
                        "members": members_val,
                        "playback": playback_val,
                        "requests": requests_val,
                        "reports": reports_val,
                    }),
                    comp_tok,
                )
            }
            "roomUpdate" => {
                let room_id = req_str(&args, &["roomId", "room_id"])?;
                let out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_update_ctx(
                            ctx,
                            &room_state,
                            room_id,
                            arg_str(&args, &["name"]),
                            arg_str(&args, &["description"]),
                            arg_str(&args, &["visibility"]),
                            arg_str(&args, &["password"]),
                            arg_i32(&args, &["maxMembers", "max_members"]),
                            arg_str(&args, &["playbackMode", "playback_mode"]),
                            arg_str(&args, &["coverUrl", "cover_url"]),
                            dev_id,
                            member_token,
                            arg_bool(&args, &["isPinned", "is_pinned"]),
                            arg_str(&args, &["repeatMode", "repeat_mode"]),
                            arg_bool(&args, &["syncVolume", "sync_volume"]),
                            arg_bool(&args, &["autoPlayQueue", "auto_play_queue"]),
                            arg_str(&args, &["requestPolicy", "request_policy"]),
                            arg_str(&args, &["linkedPlaylistId", "linked_playlist_id"]),
                            caller_perm,
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(
                    serde_json::to_value(out).map_err(|e| ngc_invalid(e.to_string()))?,
                    "",
                )
            }
            "roomDelete" => {
                if Self::is_noop_comp(&args) {
                    return mutate_ok(json!({ "ok": true, "noop": true }), "");
                }
                let room_id = Self::resolve_comp_room_id(&args)?;
                let out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_delete_ctx(
                            ctx,
                            &room_state,
                            room_id,
                            dev_id,
                            member_token,
                            caller_perm,
                            arg_str(&args, &["reason"]),
                            arg_bool(&args, &["adminBypass", "admin_bypass"]),
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(out, "")
            }
            "roomJoin" => {
                let room_id = req_str(&args, &["roomId", "room_id"])?;
                let verified_ip = if meta.is_desktop_ipc {
                    arg_str(&args, &["clientIp", "client_ip"]).or(Some(meta.client_ip.clone()))
                } else {
                    Some(meta.client_ip.clone())
                };
                let joined_dev = dev_id.clone();
                let mut out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_join_ctx(
                            ctx,
                            &room_state,
                            room_id.clone(),
                            arg_str(&args, &["password"]),
                            arg_str(&args, &["deviceName", "device_name"]),
                            dev_id,
                            verified_ip,
                            arg_str(&args, &["creatorToken", "creator_token"]),
                            arg_bool(&args, &["adminBypass", "admin_bypass"]),
                            caller_perm,
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                Self::normalize_room_json_playback(out.get_mut("room"));
                Self::normalize_room_json_members(out.get_mut("room"));
                let joined_tok = out
                    .get("member_token")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let comp_tok = format!(
                    "roomcomp:{}",
                    json!({
                        "roomId": room_id,
                        "deviceId": joined_dev,
                        "memberToken": joined_tok,
                    })
                );
                mutate_ok(out, comp_tok)
            }
            "roomLeave" => {
                if Self::is_noop_comp(&args) {
                    return mutate_ok(json!({ "ok": true, "noop": true }), "");
                }
                let room_id = Self::resolve_comp_room_id(&args)?;
                let out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_leave_ctx(
                            ctx,
                            &room_state,
                            room_id,
                            dev_id,
                            member_token,
                            caller_perm,
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(out, "")
            }
            "roomKick" => {
                let room_id = req_str(&args, &["roomId", "room_id"])?;
                let target = req_str(&args, &["targetDeviceId", "target_device_id"])?;
                let out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_kick_ctx(
                            ctx,
                            &room_state,
                            room_id,
                            target,
                            dev_id,
                            member_token,
                            caller_perm,
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(out, "")
            }
            "roomSetRole" => {
                let room_id = req_str(&args, &["roomId", "room_id"])?;
                let target = req_str(&args, &["targetDeviceId", "target_device_id"])?;
                let role = req_str(&args, &["role"])?;
                let out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_set_role_ctx(
                            ctx,
                            &room_state,
                            room_id,
                            target,
                            role,
                            dev_id,
                            member_token,
                            caller_perm,
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(out, "")
            }
            "roomPlay" => {
                if Self::is_noop_comp(&args) {
                    return mutate_ok(json!({ "ok": true, "noop": true }), "");
                }
                let room_id = Self::resolve_comp_room_id(&args)?;
                let dev_for_tok = dev_id.clone();
                let tok_for_comp = member_token.clone();
                let out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_play_ctx(
                            ctx,
                            &room_state,
                            room_id.clone(),
                            dev_id,
                            member_token,
                            caller_perm,
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                let comp_tok = format!(
                    "roomcomp:{}",
                    json!({ "roomId": room_id, "deviceId": dev_for_tok, "memberToken": tok_for_comp })
                );
                mutate_ok(out, comp_tok)
            }
            "roomPlaybackReady" => {
                let room_id = req_str(&args, &["roomId", "room_id"])?;
                let out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_playback_ready_ctx(
                            ctx,
                            &room_state,
                            room_id,
                            arg_str(&args, &["trackId", "track_id"]),
                            dev_id,
                            member_token,
                            caller_perm,
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(out, "")
            }
            "roomPause" => {
                if Self::is_noop_comp(&args) {
                    return mutate_ok(json!({ "ok": true, "noop": true }), "");
                }
                let room_id = Self::resolve_comp_room_id(&args)?;
                let dev_for_tok = dev_id.clone();
                let tok_for_comp = member_token.clone();
                let out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_pause_ctx(
                            ctx,
                            &room_state,
                            room_id.clone(),
                            dev_id,
                            member_token,
                            caller_perm,
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                let comp_tok = format!(
                    "roomcomp:{}",
                    json!({ "roomId": room_id, "deviceId": dev_for_tok, "memberToken": tok_for_comp })
                );
                mutate_ok(out, comp_tok)
            }
            "roomSkip" => {
                if Self::is_noop_comp(&args) {
                    return mutate_ok(json!({ "ok": true, "noop": true }), "");
                }
                let room_id = Self::resolve_comp_room_id(&args)?;
                let dev_for_tok = dev_id.clone();
                let tok_for_comp = member_token.clone();
                let out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_skip_ctx(
                            ctx,
                            &room_state,
                            room_id.clone(),
                            dev_id,
                            member_token,
                            caller_perm,
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                let comp_tok = format!(
                    "roomcomp:{}",
                    json!({ "roomId": room_id, "deviceId": dev_for_tok, "memberToken": tok_for_comp })
                );
                mutate_ok(out, comp_tok)
            }
            "roomPrevious" => {
                if Self::is_noop_comp(&args) {
                    return mutate_ok(json!({ "ok": true, "noop": true }), "");
                }
                let room_id = Self::resolve_comp_room_id(&args)?;
                let dev_for_tok = dev_id.clone();
                let tok_for_comp = member_token.clone();
                let out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_previous_ctx(
                            ctx,
                            &room_state,
                            room_id.clone(),
                            dev_id,
                            member_token,
                            caller_perm,
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                let comp_tok = format!(
                    "roomcomp:{}",
                    json!({ "roomId": room_id, "deviceId": dev_for_tok, "memberToken": tok_for_comp })
                );
                mutate_ok(out, comp_tok)
            }
            "roomSeek" => {
                let room_id = req_str(&args, &["roomId", "room_id"])?;
                let seconds = req_f64(&args, &["seconds"])?;
                let out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_seek_ctx(
                            ctx,
                            &room_state,
                            room_id,
                            seconds,
                            dev_id,
                            member_token,
                            caller_perm,
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(out, "")
            }
            "roomSetVolume" => {
                let room_id = req_str(&args, &["roomId", "room_id"])?;
                let value = req_f64(&args, &["value"])?;
                let out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_set_volume_ctx(
                            ctx,
                            &room_state,
                            room_id,
                            value,
                            dev_id,
                            member_token,
                            caller_perm,
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(out, "")
            }
            "roomSetRepeat" => {
                let room_id = req_str(&args, &["roomId", "room_id"])?;
                let repeat_mode = req_str(&args, &["repeatMode", "repeat_mode"])?;
                let out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_set_repeat_ctx(
                            ctx,
                            &room_state,
                            room_id,
                            repeat_mode,
                            dev_id,
                            member_token,
                            caller_perm,
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(out, "")
            }
            "roomQueueAdd" => {
                let room_id = req_str(&args, &["roomId", "room_id"])?;
                let track_id = req_str(&args, &["trackId", "track_id"])?;
                let dev_for_tok = dev_id.clone();
                let tok_for_comp = member_token.clone();
                let out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_queue_add_ctx(
                            ctx,
                            &room_state,
                            room_id.clone(),
                            track_id,
                            dev_id,
                            member_token,
                            caller_perm,
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                let added_pos = crate::room::room_get_from_state(&room_state, room_id.clone())
                    .ok()
                    .and_then(|r| r.playback.queue.len().checked_sub(1))
                    .map(|p| p as i32);
                let comp_tok = match added_pos {
                    Some(pos) => format!(
                        "roomcomp:{}",
                        json!({
                            "roomId": room_id,
                            "position": pos,
                            "deviceId": dev_for_tok,
                            "memberToken": tok_for_comp,
                        })
                    ),
                    None => "noop".to_owned(),
                };
                mutate_ok(out, comp_tok)
            }
            "roomQueueAddBatch" => {
                let room_id = req_str(&args, &["roomId", "room_id"])?;
                let track_ids =
                    arg_string_vec(&args, &["trackIds", "track_ids"]).unwrap_or_default();
                let deduplicate = crate::connectors::arg_bool(&args, &["deduplicate"]);
                let out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_queue_add_batch_ctx(
                            ctx,
                            &room_state,
                            room_id,
                            track_ids,
                            dev_id,
                            member_token,
                            caller_perm,
                            deduplicate,
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(out, "")
            }
            "roomQueueRemove" => {
                if Self::is_noop_comp(&args) {
                    return mutate_ok(json!({ "ok": true, "noop": true }), "");
                }
                let room_id = Self::resolve_comp_room_id(&args)?;
                let position = arg_i32(&args, &["position"])
                    .or_else(|| Self::comp_meta(&args).and_then(|c| arg_i32(&c, &["position"])))
                    .ok_or_else(|| ngc_invalid("missing integer position"))?;
                let out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_queue_remove_ctx(
                            ctx,
                            &room_state,
                            room_id,
                            position,
                            dev_id,
                            member_token,
                            caller_perm,
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(out, "")
            }
            "roomQueueReorder" => {
                let room_id = req_str(&args, &["roomId", "room_id"])?;
                let from =
                    arg_i32(&args, &["from"]).ok_or_else(|| ngc_invalid("missing integer from"))?;
                let to =
                    arg_i32(&args, &["to"]).ok_or_else(|| ngc_invalid("missing integer to"))?;
                let out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_queue_reorder_ctx(
                            ctx,
                            &room_state,
                            room_id,
                            from,
                            to,
                            dev_id,
                            member_token,
                            caller_perm,
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(out, "")
            }
            "roomQueueClear" => {
                let room_id = req_str(&args, &["roomId", "room_id"])?;
                let out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_queue_clear_ctx(
                            ctx,
                            &room_state,
                            room_id,
                            dev_id,
                            member_token,
                            caller_perm,
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(out, "")
            }
            "roomQueueAddPlaylist" => {
                let room_id = req_str(&args, &["roomId", "room_id"])?;
                let playlist_id = req_str(&args, &["playlistId", "playlist_id"])?;
                let replace = crate::connectors::arg_bool(&args, &["replace"]);
                let deduplicate = crate::connectors::arg_bool(&args, &["deduplicate"]);
                let out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_queue_add_playlist_ctx(
                            ctx,
                            &room_state,
                            room_id,
                            playlist_id,
                            dev_id,
                            member_token,
                            caller_perm,
                            replace,
                            deduplicate,
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(out, "")
            }
            "roomHeartbeat" => {
                let room_id = req_str(&args, &["roomId", "room_id"])?;
                let out = crate::room::room_heartbeat_from_state(
                    &room_state,
                    room_id,
                    dev_id,
                    member_token,
                    arg_str(&args, &["agentSessionId", "agent_session_id"]),
                    caller_perm,
                )
                .await
                .map_err(ngc_from_domain_err)?;
                mutate_ok(out, "")
            }
            "roomTransferOwnership" => {
                let room_id = req_str(&args, &["roomId", "room_id"])?;
                let target = req_str(&args, &["targetDeviceId", "target_device_id"])?;
                let out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_transfer_ownership_ctx(
                            ctx,
                            &room_state,
                            room_id,
                            target,
                            dev_id,
                            member_token,
                            caller_perm,
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(out, "")
            }
            "roomSaveAsPlaylist" => {
                let room_id = req_str(&args, &["roomId", "room_id"])?;
                let playlist_name = req_str(&args, &["playlistName", "playlist_name"])?;
                let out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_save_as_playlist_ctx(
                            ctx,
                            &room_state,
                            room_id,
                            playlist_name,
                            dev_id,
                            member_token,
                            caller_perm,
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(out, "")
            }
            "roomRequestAdd" => {
                let room_id = req_str(&args, &["roomId", "room_id"])?;
                let track_id = req_str(&args, &["trackId", "track_id"])?;
                let dev_for_tok = dev_id.clone();
                let tok_for_comp = member_token.clone();
                let out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_request_add_ctx(
                            ctx,
                            &room_state,
                            room_id.clone(),
                            track_id,
                            arg_str(&args, &["note"]),
                            dev_id,
                            member_token,
                            caller_perm,
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                let comp_tok = out
                    .get("request")
                    .and_then(|r| r.get("id"))
                    .and_then(Value::as_str)
                    .map(|req_id| {
                        format!(
                            "roomcomp:{}",
                            json!({
                                "roomId": room_id,
                                "requestId": req_id,
                                "deviceId": dev_for_tok,
                                "memberToken": tok_for_comp,
                            })
                        )
                    })
                    .unwrap_or_else(|| "noop".to_owned());
                mutate_ok(out, comp_tok)
            }
            "roomRequestVote" => {
                let room_id = req_str(&args, &["roomId", "room_id"])?;
                let request_id = req_str(&args, &["requestId", "request_id"])?;
                let out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_request_vote_ctx(
                            ctx,
                            &room_state,
                            room_id,
                            request_id,
                            dev_id,
                            member_token,
                            caller_perm,
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(out, "")
            }
            "roomRequestApprove" => {
                let room_id = req_str(&args, &["roomId", "room_id"])?;
                let request_id = req_str(&args, &["requestId", "request_id"])?;
                let out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_request_approve_ctx(
                            ctx,
                            &room_state,
                            room_id,
                            request_id,
                            arg_str(&args, &["mode"]),
                            arg_str(&args, &["saveToPlaylistId", "save_to_playlist_id"]),
                            dev_id,
                            member_token,
                            caller_perm,
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(out, "")
            }
            "roomRequestReject" => {
                let room_id = req_str(&args, &["roomId", "room_id"])?;
                let request_id = req_str(&args, &["requestId", "request_id"])?;
                let out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_request_reject_ctx(
                            ctx,
                            &room_state,
                            room_id,
                            request_id,
                            dev_id,
                            member_token,
                            caller_perm,
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(out, "")
            }
            "roomRequestRemove" => {
                if Self::is_noop_comp(&args) {
                    return mutate_ok(json!({ "ok": true, "noop": true }), "");
                }
                let room_id = Self::resolve_comp_room_id(&args)?;
                let request_id = arg_str(&args, &["requestId", "request_id"])
                    .or_else(|| {
                        Self::comp_meta(&args)
                            .and_then(|c| arg_str(&c, &["requestId", "request_id"]))
                    })
                    .ok_or_else(|| ngc_invalid("missing required string argument: requestId"))?;
                let out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_request_remove_ctx(
                            ctx,
                            &room_state,
                            room_id,
                            request_id,
                            dev_id,
                            member_token,
                            caller_perm,
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(out, "")
            }
            "roomReport" => {
                let room_id = req_str(&args, &["roomId", "room_id"])?;
                let reason = req_str(&args, &["reason"])?;
                let out = self
                    .handles
                    .with_room_ctx(|ctx| {
                        crate::room::room_report_ctx(
                            ctx,
                            &room_state,
                            room_id,
                            reason,
                            dev_id,
                            arg_str(&args, &["reporterName", "reporter_name"]),
                            member_token,
                            caller_perm,
                        )
                    })
                    .await
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(out, "")
            }
            other => Err(ngc_invalid(format!("unknown rooms mutation `{other}`"))),
        }
    }

    async fn subscribe(
        &self,
        request: SubscribeRequest,
        scope: CallScope,
    ) -> NgcResult<BoxStream<Event>> {
        let op = strip_branch(&request.operation, "rooms");
        if op != "roomEvents" && op != "room_events" {
            return Err(ngc_invalid(format!("unknown rooms subscription `{op}`")));
        }

        let mut args = prost_struct_to_map(request.arguments.as_ref());
        let _meta = caller_meta_and_sanitize(&mut args)?;
        let filter_room_id = arg_str(&args, &["roomId", "room_id"])
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());

        let rx = self.handles.subscribe_events();
        Ok(broadcast_events_stream(rx, scope.cancel, move |ev_name, ev_payload| {
            let is_room_ev = ev_name.starts_with("room-") || ev_name == "agent-room-action";
            if !is_room_ev || crate::is_host_local_event(ev_name) {
                return None;
            }
            let ev_room_id = ev_payload
                .get("room_id")
                .or_else(|| ev_payload.get("roomId"))
                .and_then(Value::as_str);
            if let Some(ref want_id) = filter_room_id {
                if ev_room_id != Some(want_id.as_str()) {
                    return None;
                }
            }
            let payload_json = ev_payload.to_string();
            let obj = ev_payload.as_object();
            let track_val = obj.and_then(|m| m.get("track")).cloned();
            let track_id = track_val
                .as_ref()
                .and_then(|t| t.get("id"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let action = obj
                .and_then(|m| m.get("action"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let target_device_id = obj
                .and_then(|m| m.get("target_device_id").or_else(|| m.get("targetDeviceId")))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let device_id = obj
                .and_then(|m| m.get("device_id").or_else(|| m.get("deviceId")))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let role = obj
                .and_then(|m| m.get("role"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let is_playing = obj.and_then(|m| m.get("is_playing")).and_then(Value::as_bool);
            let position_seconds = obj
                .and_then(|m| m.get("position_seconds"))
                .and_then(Value::as_f64);
            let volume = obj.and_then(|m| m.get("volume")).and_then(Value::as_f64);
            let report_count = obj.and_then(|m| m.get("report_count")).and_then(Value::as_i64);
            let typed_payload = json!({
                "track": track_val,
                "trackId": track_id,
                "action": action,
                "target_device_id": target_device_id,
                "position_seconds": position_seconds,
                "is_playing": is_playing,
                "volume": volume,
                "queue": obj.and_then(|m| m.get("queue")).cloned(),
                "history": obj.and_then(|m| m.get("history")).cloned(),
                "requests": obj.and_then(|m| m.get("requests")).cloned(),
                "meta": obj.and_then(|m| m.get("meta")).cloned(),
                "reports": obj.and_then(|m| m.get("reports")).cloned(),
                "device_id": device_id,
                "device_name": obj.and_then(|m| m.get("device_name")).and_then(Value::as_str),
                "role": role,
                "new_owner_device_id": obj.and_then(|m| m.get("new_owner_device_id")).and_then(Value::as_str),
                "new_owner_name": obj.and_then(|m| m.get("new_owner_name")).and_then(Value::as_str),
                "reason": obj.and_then(|m| m.get("reason")).and_then(Value::as_str),
                "room_name": obj.and_then(|m| m.get("room_name")).and_then(Value::as_str),
                "report_id": obj.and_then(|m| m.get("report_id")).and_then(Value::as_str),
                "reporter_device_id": obj.and_then(|m| m.get("reporter_device_id")).and_then(Value::as_str),
                "report_count": report_count,
            });
            Some(json!({
                "event": ev_name,
                "roomId": ev_room_id,
                "room_id": ev_room_id,
                "device_id": device_id,
                "role": role,
                "is_playing": is_playing,
                "position_seconds": position_seconds,
                "volume": volume,
                "report_count": report_count,
                "payload": typed_payload,
                "payload_json": payload_json,
                "timestamp_ms": now_unix_ms(),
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
    async fn rooms_subscribe_forwards_agent_room_action_and_drops_host_local() {
        let dir = tempfile::TempDir::new().unwrap();
        let handles = OmniRuntimeHandles::for_test(dir.path()).unwrap();
        let conn = RoomsConnector::new(Arc::clone(&handles));
        let scope = CallScope::for_test(tokio::time::Instant::now() + Duration::from_secs(5));
        let cancel = scope.cancel.clone();
        let mut stream = conn
            .subscribe(
                SubscribeRequest {
                    operation: "rooms.roomEvents".to_owned(),
                    ..Default::default()
                },
                scope,
            )
            .await
            .unwrap();

        handles.emit_event("room-audio-position", json!([12.0, true]));
        handles.emit_event(
            "agent-room-action",
            json!({
                "action": "sync_joined",
                "room_id": "r-cafe-1",
                "target_device_id": "guest-browser-1",
            }),
        );

        let ev = tokio::time::timeout(Duration::from_secs(2), stream.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let map = prost_struct_to_map(ev.payload.as_ref());
        assert_eq!(map.get("event").and_then(Value::as_str), Some("agent-room-action"));
        assert_eq!(map.get("roomId").and_then(Value::as_str), Some("r-cafe-1"));
        let p = map.get("payload").and_then(Value::as_object).unwrap();
        assert_eq!(p.get("action").and_then(Value::as_str), Some("sync_joined"));
        assert_eq!(
            p.get("target_device_id").and_then(Value::as_str),
            Some("guest-browser-1")
        );
        cancel.cancel();
    }
}
