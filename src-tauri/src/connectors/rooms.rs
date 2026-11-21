//! `rooms` GAP Connector (`TrustTier::T0`, 34 operations).
//!
//! Exposes all 33 `room_*` Collaborative & Café Listening Room v2 commands plus
//! `getRoomShareInfo`, delegating directly to `crate::room::*` with verified `OMNI_CALLER_CTX`
//! identity (`_caller_permission`, `_client_ip`, `_paired_device_id`), constant-time token checks,
//! `is_pinned` write immunity, and `@join` from `rooms_RoomPlayback.track` -> `library.getTracks`.

use std::sync::Arc;

use gap_ngc_sdk::connector::{BoxStream, CallScope, Connector, NgcResult};
use gap_proto::ngc::v1::{
    DescribeRequest, DescribeResponse, MutateRequest, MutateResponse, OpKind as ProtoOpKind,
    Protocol, QueryRequest, QueryResponse, SideEffectHint,
};
use serde_json::{Value, json};

use crate::connectors::{
    CallerMeta, OmniRuntimeHandles, arg_bool, arg_i32, arg_str, arg_string_vec,
    caller_meta_and_sanitize, describe_ok, ex, mutate_dry_run_ok, mutate_ok, ngc_from_domain_err,
    ngc_invalid, ok_json_scalar_stream, ok_object_stream, ok_single_object_stream, op_desc,
    prost_struct_to_map, req_f64, req_str, strip_branch,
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
    request_policy: String!
    creator_device_id: ID!
    linked_playlist_id: ID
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
    request_policy: String!
    creator_device_id: ID!
    linked_playlist_id: ID
    member_count: Int!
    report_count: Int!
    reports: [JSON!]!
}

type RoomPlayback {
    trackId: ID
    position_seconds: Float!
    is_playing: Boolean!
    volume: Float!
    queue: [JSON!]!
    history: [JSON!]!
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
    members: JSON!
    playback: RoomPlayback!
    requests: [RoomRequestEntry!]!
    reports: [JSON!]!
}

type Query {
    roomList(deviceId: ID, device_id: ID): [RoomListEntry!]!
    roomGet(roomId: ID, room_id: ID): RoomData
    roomRequestList(roomId: ID, room_id: ID): [RoomRequestEntry!]!
    getRoomShareInfo: JSON!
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
        requestPolicy: String,
        request_policy: String,
        linkedPlaylistId: ID,
        linked_playlist_id: ID
    ): JSON!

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
    ): JSON!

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
    ): JSON!

    roomLeave(
        roomId: ID,
        room_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): JSON!

    roomKick(
        roomId: ID,
        room_id: ID,
        targetDeviceId: ID,
        target_device_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): JSON!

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
    ): JSON!

    roomPlay(
        roomId: ID,
        room_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): JSON!

    roomPlaybackReady(
        roomId: ID,
        room_id: ID,
        trackId: ID,
        track_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): JSON!

    roomPause(
        roomId: ID,
        room_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): JSON!

    roomSkip(
        roomId: ID,
        room_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): JSON!

    roomPrevious(
        roomId: ID,
        room_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): JSON!

    roomSeek(
        roomId: ID,
        room_id: ID,
        seconds: Float!,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): JSON!

    roomSetVolume(
        roomId: ID,
        room_id: ID,
        value: Float!,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): JSON!

    roomSetRepeat(
        roomId: ID,
        room_id: ID,
        repeatMode: String,
        repeat_mode: String,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): JSON!

    roomQueueAdd(
        roomId: ID,
        room_id: ID,
        trackId: ID,
        track_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): JSON!

    roomQueueAddBatch(
        roomId: ID,
        room_id: ID,
        trackIds: [ID!],
        track_ids: [ID!],
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): JSON!

    roomQueueRemove(
        roomId: ID,
        room_id: ID,
        position: Int!,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): JSON!

    roomQueueReorder(
        roomId: ID,
        room_id: ID,
        from: Int!,
        to: Int!,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): JSON!

    roomQueueClear(
        roomId: ID,
        room_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): JSON!

    roomQueueAddPlaylist(
        roomId: ID,
        room_id: ID,
        playlistId: ID,
        playlist_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): JSON!

    roomHeartbeat(
        roomId: ID,
        room_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String,
        agentSessionId: ID,
        agent_session_id: ID
    ): JSON!

    roomTransferOwnership(
        roomId: ID,
        room_id: ID,
        targetDeviceId: ID,
        target_device_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): JSON!

    roomSaveAsPlaylist(
        roomId: ID,
        room_id: ID,
        playlistName: String,
        playlist_name: String,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): JSON!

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
    ): JSON!

    roomRequestVote(
        roomId: ID,
        room_id: ID,
        requestId: ID,
        request_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): JSON!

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
    ): JSON!

    roomRequestReject(
        roomId: ID,
        room_id: ID,
        requestId: ID,
        request_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): JSON!

    roomRequestRemove(
        roomId: ID,
        room_id: ID,
        requestId: ID,
        request_id: ID,
        deviceId: ID,
        device_id: ID,
        memberToken: String,
        member_token: String
    ): JSON!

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
    ): JSON!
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

    fn room_data_to_row(data: crate::room::RoomData) -> Result<Value, String> {
        let track_id = data
            .playback
            .track
            .as_ref()
            .and_then(|t| t.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let queue_val = serde_json::to_value(&data.playback.queue).map_err(|e| e.to_string())?;
        let history_val =
            serde_json::to_value(&data.playback.history).map_err(|e| e.to_string())?;
        let meta_val = serde_json::to_value(&data.meta).map_err(|e| e.to_string())?;
        let members_val = serde_json::to_value(&data.members).map_err(|e| e.to_string())?;
        let requests_val = serde_json::to_value(&data.requests).map_err(|e| e.to_string())?;
        let reports_val = serde_json::to_value(&data.reports).map_err(|e| e.to_string())?;

        Ok(json!({
            "meta": meta_val,
            "members": members_val,
            "playback": {
                "trackId": track_id,
                "position_seconds": data.playback.position_seconds,
                "is_playing": data.playback.is_playing,
                "volume": data.playback.volume,
                "queue": queue_val,
                "history": history_val
            },
            "requests": requests_val,
            "reports": reports_val
        }))
    }
}

impl Connector for RoomsConnector {
    async fn describe(
        &self,
        _request: DescribeRequest,
        _scope: CallScope,
    ) -> NgcResult<DescribeResponse> {
        let operations = vec![
            op_desc("roomList", ProtoOpKind::Query, SideEffectHint::SeNone, "List active Collaborative & Cafe listening rooms.", vec![
                ex("List listening rooms", "query { roomList { id name member_count is_pinned } }"),
                ex("Liệt kê các phòng nghe nhạc đang mở", "query { roomList { id name member_count } }"),
                ex("列出所有活跃音乐房间", "query { roomList { id name member_count } }"),
            ], "", false, vec!["id"]),
            op_desc("roomGet", ProtoOpKind::Query, SideEffectHint::SeNone, "Get full room state including members, playback (with @join track), and requests.", vec![
                ex("Get room details and current playing track", "query { roomGet(roomId: \"r1\") { meta { id name } playback { trackId track { id title } } } }"),
                ex("Xem chi tiết phòng nghe nhạc", "query { roomGet(roomId: \"r1\") { meta { name } playback { is_playing track { title } } } }"),
                ex("获取房间详情与正在播放的歌曲", "query { roomGet(roomId: \"r1\") { meta { name } playback { track { title } } } }"),
            ], "", false, vec!["roomId"]),
            op_desc("roomRequestList", ProtoOpKind::Query, SideEffectHint::SeNone, "List pending song requests in a listening room.", vec![
                ex("List song requests in a room", "query { roomRequestList(roomId: \"r1\") { id track_id title upvotes } }"),
                ex("Xem danh sách yêu cầu bài hát trong phòng", "query { roomRequestList(roomId: \"r1\") { id title } }"),
                ex("查看房间点歌请求列表", "query { roomRequestList(roomId: \"r1\") { id title } }"),
            ], "", false, vec!["roomId"]),
            op_desc("getRoomShareInfo", ProtoOpKind::Query, SideEffectHint::SeNone, "Get Cafe QR URL, guest token, and LAN sharing endpoints.", vec![
                ex("Get room share QR link and guest token", "query { getRoomShareInfo }"),
                ex("Lấy link chia sẻ và mã khách mời quán cafe", "query { getRoomShareInfo }"),
                ex("获取房间分享二维码链接与访客令牌", "query { getRoomShareInfo }"),
            ], "", false, vec![]),
            op_desc("roomCreate", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Create a collaborative or Cafe listening room.", vec![
                ex("Create a new listening room", "mutation { roomCreate(name: \"Chill Cafe\") }"),
                ex("Tạo phòng nghe nhạc mới", "mutation { roomCreate(name: \"Phòng Chill\") }"),
                ex("创建新的协作听歌房间", "mutation { roomCreate(name: \"Chill Room\") }"),
            ], "rooms.roomDelete", true, vec!["name"]),
            op_desc("roomUpdate", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Update room settings (admin only; is_pinned locked to write callers).", vec![
                ex("Update room name or playback mode", "mutation { roomUpdate(roomId: \"r1\", playbackMode: \"jukebox\") { id name } }"),
                ex("Cập nhật cài đặt phòng", "mutation { roomUpdate(roomId: \"r1\", name: \"New Name\") { id } }"),
                ex("更新房间设置", "mutation { roomUpdate(roomId: \"r1\", name: \"New Name\") { id } }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomDelete", ProtoOpKind::Mutation, SideEffectHint::SeIrreversible, "Delete a listening room (owner or write admin bypass).", vec![
                ex("Delete a listening room", "mutation { roomDelete(roomId: \"r1\") }"),
                ex("Xoá phòng nghe nhạc", "mutation { roomDelete(roomId: \"r1\") }"),
                ex("删除音乐房间", "mutation { roomDelete(roomId: \"r1\") }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomJoin", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Join a listening room and receive member_token.", vec![
                ex("Join a listening room", "mutation { roomJoin(roomId: \"r1\", deviceId: \"web-1\") }"),
                ex("Tham gia phòng nghe nhạc", "mutation { roomJoin(roomId: \"r1\", deviceId: \"web-1\") }"),
                ex("加入音乐房间", "mutation { roomJoin(roomId: \"r1\", deviceId: \"web-1\") }"),
            ], "rooms.roomLeave", true, vec!["roomId"]),
            op_desc("roomLeave", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Leave a listening room with automatic host succession.", vec![
                ex("Leave a listening room", "mutation { roomLeave(roomId: \"r1\", deviceId: \"web-1\", memberToken: \"tok\") }"),
                ex("Rời khỏi phòng nghe nhạc", "mutation { roomLeave(roomId: \"r1\", deviceId: \"web-1\", memberToken: \"tok\") }"),
                ex("离开音乐房间", "mutation { roomLeave(roomId: \"r1\", deviceId: \"web-1\", memberToken: \"tok\") }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomKick", ProtoOpKind::Mutation, SideEffectHint::SeIrreversible, "Kick a participant from a listening room (owner only).", vec![
                ex("Kick a member from the room", "mutation { roomKick(roomId: \"r1\", targetDeviceId: \"bad-1\") }"),
                ex("Mời thành viên ra khỏi phòng", "mutation { roomKick(roomId: \"r1\", targetDeviceId: \"bad-1\") }"),
                ex("将成员踢出房间", "mutation { roomKick(roomId: \"r1\", targetDeviceId: \"bad-1\") }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomSetRole", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Promote or demote a member role (dj or listener).", vec![
                ex("Promote a member to DJ role", "mutation { roomSetRole(roomId: \"r1\", targetDeviceId: \"web-1\", role: \"dj\") }"),
                ex("Cấp quyền DJ cho thành viên phòng", "mutation { roomSetRole(roomId: \"r1\", targetDeviceId: \"web-1\", role: \"dj\") }"),
                ex("设置房间成员角色为DJ", "mutation { roomSetRole(roomId: \"r1\", targetDeviceId: \"web-1\", role: \"dj\") }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomPlay", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Start or resume synchronized room playback.", vec![
                ex("Start room playback", "mutation { roomPlay(roomId: \"r1\") }"),
                ex("Phát nhạc trong phòng", "mutation { roomPlay(roomId: \"r1\") }"),
                ex("开始播放房间音乐", "mutation { roomPlay(roomId: \"r1\") }"),
            ], "rooms.roomPause", true, vec!["roomId"]),
            op_desc("roomPlaybackReady", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Signal synchronized room playback buffer ready.", vec![
                ex("Report room track buffer ready", "mutation { roomPlaybackReady(roomId: \"r1\", deviceId: \"web-1\", memberToken: \"tok\") }"),
                ex("Báo thiết bị sẵn sàng đồng bộ nhạc phòng", "mutation { roomPlaybackReady(roomId: \"r1\", deviceId: \"web-1\", memberToken: \"tok\") }"),
                ex("通知房间播放缓冲已就绪", "mutation { roomPlaybackReady(roomId: \"r1\", deviceId: \"web-1\", memberToken: \"tok\") }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomPause", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Pause synchronized room playback.", vec![
                ex("Pause room playback", "mutation { roomPause(roomId: \"r1\") }"),
                ex("Tạm dừng nhạc trong phòng", "mutation { roomPause(roomId: \"r1\") }"),
                ex("暂停房间播放", "mutation { roomPause(roomId: \"r1\") }"),
            ], "rooms.roomPlay", true, vec!["roomId"]),
            op_desc("roomSkip", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Skip to next track in room queue.", vec![
                ex("Skip to next song in room", "mutation { roomSkip(roomId: \"r1\") }"),
                ex("Chuyển bài tiếp theo trong phòng", "mutation { roomSkip(roomId: \"r1\") }"),
                ex("切到房间下一首歌", "mutation { roomSkip(roomId: \"r1\") }"),
            ], "rooms.roomPrevious", true, vec!["roomId"]),
            op_desc("roomPrevious", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Go back to previous song in room history.", vec![
                ex("Play previous song in room", "mutation { roomPrevious(roomId: \"r1\") }"),
                ex("Quay lại bài trước trong phòng", "mutation { roomPrevious(roomId: \"r1\") }"),
                ex("播放房间上一首歌曲", "mutation { roomPrevious(roomId: \"r1\") }"),
            ], "rooms.roomSkip", true, vec!["roomId"]),
            op_desc("roomSeek", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Seek synchronized room playback position in seconds.", vec![
                ex("Seek room playback position", "mutation { roomSeek(roomId: \"r1\", seconds: 42.0) }"),
                ex("Tua vị trí phát nhạc phòng", "mutation { roomSeek(roomId: \"r1\", seconds: 42.0) }"),
                ex("跳转房间播放进度", "mutation { roomSeek(roomId: \"r1\", seconds: 42.0) }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomSetVolume", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Set synchronized room volume.", vec![
                ex("Set room volume", "mutation { roomSetVolume(roomId: \"r1\", value: 0.8) }"),
                ex("Chỉnh âm lượng phòng", "mutation { roomSetVolume(roomId: \"r1\", value: 0.8) }"),
                ex("调节房间音量", "mutation { roomSetVolume(roomId: \"r1\", value: 0.8) }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomSetRepeat", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Set room repeat mode (off, all, one).", vec![
                ex("Set room repeat mode", "mutation { roomSetRepeat(roomId: \"r1\", repeatMode: \"all\") }"),
                ex("Chỉnh chế độ lặp lại của phòng", "mutation { roomSetRepeat(roomId: \"r1\", repeatMode: \"all\") }"),
                ex("设置房间循环播放模式", "mutation { roomSetRepeat(roomId: \"r1\", repeatMode: \"all\") }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomQueueAdd", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Append a track to the room queue.", vec![
                ex("Add a track to room queue", "mutation { roomQueueAdd(roomId: \"r1\", trackId: \"t1\") }"),
                ex("Thêm bài hát vào hàng đợi phòng", "mutation { roomQueueAdd(roomId: \"r1\", trackId: \"t1\") }"),
                ex("添加歌曲到房间队列", "mutation { roomQueueAdd(roomId: \"r1\", trackId: \"t1\") }"),
            ], "rooms.roomQueueRemove", true, vec!["roomId"]),
            op_desc("roomQueueAddBatch", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Batch append multiple tracks to room queue.", vec![
                ex("Add multiple tracks to room queue", "mutation { roomQueueAddBatch(roomId: \"r1\", trackIds: [\"t1\", \"t2\"]) }"),
                ex("Thêm nhiều bài hát vào hàng đợi phòng", "mutation { roomQueueAddBatch(roomId: \"r1\", trackIds: [\"t1\", \"t2\"]) }"),
                ex("批量添加歌曲到房间队列", "mutation { roomQueueAddBatch(roomId: \"r1\", trackIds: [\"t1\", \"t2\"]) }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomQueueRemove", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Remove a track at queue index from room queue.", vec![
                ex("Remove item from room queue", "mutation { roomQueueRemove(roomId: \"r1\", position: 0) }"),
                ex("Xoá bài khỏi hàng đợi phòng", "mutation { roomQueueRemove(roomId: \"r1\", position: 0) }"),
                ex("从房间队列移除歌曲", "mutation { roomQueueRemove(roomId: \"r1\", position: 0) }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomQueueReorder", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Reorder a track in the room queue.", vec![
                ex("Reorder room queue items", "mutation { roomQueueReorder(roomId: \"r1\", from: 0, to: 1) }"),
                ex("Sắp xếp lại hàng đợi phòng", "mutation { roomQueueReorder(roomId: \"r1\", from: 0, to: 1) }"),
                ex("调整房间队列顺序", "mutation { roomQueueReorder(roomId: \"r1\", from: 0, to: 1) }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomQueueClear", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Clear all queued tracks in room.", vec![
                ex("Clear room queue", "mutation { roomQueueClear(roomId: \"r1\") }"),
                ex("Xoá sạch hàng đợi phòng", "mutation { roomQueueClear(roomId: \"r1\") }"),
                ex("清空房间队列", "mutation { roomQueueClear(roomId: \"r1\") }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomQueueAddPlaylist", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Append all tracks from a local playlist into room queue.", vec![
                ex("Load playlist tracks into room queue", "mutation { roomQueueAddPlaylist(roomId: \"r1\", playlistId: \"p1\") }"),
                ex("Thêm toàn bộ playlist vào hàng đợi phòng", "mutation { roomQueueAddPlaylist(roomId: \"r1\", playlistId: \"p1\") }"),
                ex("将播放列表加入房间队列", "mutation { roomQueueAddPlaylist(roomId: \"r1\", playlistId: \"p1\") }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomHeartbeat", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Keep member presence alive inside a room (25s interval, 90s timeout).", vec![
                ex("Send room presence heartbeat", "mutation { roomHeartbeat(roomId: \"r1\", deviceId: \"web-1\", memberToken: \"tok\") }"),
                ex("Gửi tín hiệu giữ kết nối phòng", "mutation { roomHeartbeat(roomId: \"r1\", deviceId: \"web-1\", memberToken: \"tok\") }"),
                ex("发送房间心跳保持在线", "mutation { roomHeartbeat(roomId: \"r1\", deviceId: \"web-1\", memberToken: \"tok\") }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomTransferOwnership", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Transfer room owner role to another member.", vec![
                ex("Transfer room host role", "mutation { roomTransferOwnership(roomId: \"r1\", targetDeviceId: \"web-2\") }"),
                ex("Chuyển quyền chủ phòng cho người khác", "mutation { roomTransferOwnership(roomId: \"r1\", targetDeviceId: \"web-2\") }"),
                ex("转让房间房主权限", "mutation { roomTransferOwnership(roomId: \"r1\", targetDeviceId: \"web-2\") }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomSaveAsPlaylist", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Save room queue and history as a permanent local playlist (write-only).", vec![
                ex("Save room songs as playlist", "mutation { roomSaveAsPlaylist(roomId: \"r1\", playlistName: \"Room Mix\") }"),
                ex("Lưu danh sách nhạc phòng thành playlist", "mutation { roomSaveAsPlaylist(roomId: \"r1\", playlistName: \"Room Mix\") }"),
                ex("将房间歌单保存为本地播放列表", "mutation { roomSaveAsPlaylist(roomId: \"r1\", playlistName: \"Room Mix\") }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomRequestAdd", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Submit a listener song request in a Cafe listening room.", vec![
                ex("Request a song in a room", "mutation { roomRequestAdd(roomId: \"r1\", trackId: \"t1\", deviceId: \"guest-1\", memberToken: \"tok\") }"),
                ex("Yêu cầu bài hát trong phòng cafe", "mutation { roomRequestAdd(roomId: \"r1\", trackId: \"t1\", deviceId: \"guest-1\", memberToken: \"tok\") }"),
                ex("在房间内点歌", "mutation { roomRequestAdd(roomId: \"r1\", trackId: \"t1\", deviceId: \"guest-1\", memberToken: \"tok\") }"),
            ], "rooms.roomRequestRemove", true, vec!["roomId"]),
            op_desc("roomRequestVote", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Toggle upvote on a pending room song request.", vec![
                ex("Vote for a song request", "mutation { roomRequestVote(roomId: \"r1\", requestId: \"req1\", deviceId: \"guest-1\", memberToken: \"tok\") }"),
                ex("Bình chọn cho bài hát yêu cầu", "mutation { roomRequestVote(roomId: \"r1\", requestId: \"req1\", deviceId: \"guest-1\", memberToken: \"tok\") }"),
                ex("为房间点歌请求投票", "mutation { roomRequestVote(roomId: \"r1\", requestId: \"req1\", deviceId: \"guest-1\", memberToken: \"tok\") }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomRequestApprove", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Approve a song request and play next or append to room queue (DJ/owner).", vec![
                ex("Approve a song request", "mutation { roomRequestApprove(roomId: \"r1\", requestId: \"req1\") }"),
                ex("Duyệt yêu cầu bài hát trong phòng", "mutation { roomRequestApprove(roomId: \"r1\", requestId: \"req1\") }"),
                ex("批准房间点歌请求", "mutation { roomRequestApprove(roomId: \"r1\", requestId: \"req1\") }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomRequestReject", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Reject and dismiss a pending song request (DJ/owner).", vec![
                ex("Reject a song request", "mutation { roomRequestReject(roomId: \"r1\", requestId: \"req1\") }"),
                ex("Từ chối yêu cầu bài hát", "mutation { roomRequestReject(roomId: \"r1\", requestId: \"req1\") }"),
                ex("拒绝房间点歌请求", "mutation { roomRequestReject(roomId: \"r1\", requestId: \"req1\") }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomRequestRemove", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Withdraw your own pending song request.", vec![
                ex("Remove own song request", "mutation { roomRequestRemove(roomId: \"r1\", requestId: \"req1\", deviceId: \"guest-1\", memberToken: \"tok\") }"),
                ex("Huỷ yêu cầu bài hát của bản thân", "mutation { roomRequestRemove(roomId: \"r1\", requestId: \"req1\", deviceId: \"guest-1\", memberToken: \"tok\") }"),
                ex("撤回自己的点歌请求", "mutation { roomRequestRemove(roomId: \"r1\", requestId: \"req1\", deviceId: \"guest-1\", memberToken: \"tok\") }"),
            ], "", true, vec!["roomId"]),
            op_desc("roomReport", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Report inappropriate room behavior or content to host admin.", vec![
                ex("Report a room issue", "mutation { roomReport(roomId: \"r1\", reason: \"spam\", deviceId: \"guest-1\", memberToken: \"tok\") }"),
                ex("Báo cáo vi phạm trong phòng nghe nhạc", "mutation { roomReport(roomId: \"r1\", reason: \"spam\", deviceId: \"guest-1\", memberToken: \"tok\") }"),
                ex("举报房间违规内容", "mutation { roomReport(roomId: \"r1\", reason: \"spam\", deviceId: \"guest-1\", memberToken: \"tok\") }"),
            ], "", true, vec!["roomId"]),
        ];

        describe_ok(
            "omni-music-rooms",
            Protocol::Custom,
            "rooms-v2",
            SDL,
            operations,
            vec!["RoomData", "RoomMeta", "RoomPlayback", "RoomRequestEntry"],
            "Collaborative & Cafe Listening Rooms v2",
            false,
            false,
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
                let room_id = req_str(&args, &["roomId", "room_id"])?;
                match crate::room::room_get_from_state(&room_state, room_id) {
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
                ok_json_scalar_stream("getRoomShareInfo", info)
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
        let member_token = Self::resolve_comp_member_token(&args);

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
                mutate_ok(
                    serde_json::to_value(out).map_err(|e| ngc_invalid(e.to_string()))?,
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
                let out = self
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
}
