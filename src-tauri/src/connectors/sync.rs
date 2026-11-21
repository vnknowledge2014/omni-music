//! `sync` GAP Connector (`TrustTier::T0`, 7 operations).
//!
//! Handles cross-device Spotify-Connect style playback snapshots (`getPlaybackState`,
//! `publishPlaybackState`, `sendRemoteCommand`) and targeted SSE browser/self client control
//! (`clientPlaybackAction`, `clientQueueAction`, `clientNavigateUi`, `clientSleepTimer`),
//! strictly scoped to `target_device_id` so remote browser/guest callers never command
//! Mac host hardware speakers directly.

use std::sync::Arc;

use tauri::Manager;
use gap_ngc_sdk::connector::{BoxStream, CallScope, Connector, NgcResult};
use gap_proto::ngc::v1::{
    DescribeRequest, DescribeResponse, MutateRequest, MutateResponse, OpKind as ProtoOpKind,
    Protocol, QueryRequest, QueryResponse, SideEffectHint,
};
use serde_json::{Value, json};

use crate::connectors::{
    CallerMeta, OmniRuntimeHandles, arg_f64, arg_str, arg_string_vec, arg_val,
    caller_meta_and_sanitize, describe_ok, ex, mutate_dry_run_ok, mutate_ok, ngc_from_domain_err,
    ngc_invalid, ok_json_scalar_stream, op_desc, prost_struct_to_map, req_str, strip_branch,
};

const SDL: &str = r#"
type Query {
    getPlaybackState: JSON
}

type Mutation {
    publishPlaybackState(
        snapshot: JSON,
        deviceId: ID,
        device_id: ID,
        deviceName: String,
        device_name: String,
        isPlaying: Boolean,
        is_playing: Boolean,
        positionSeconds: Float,
        position_seconds: Float,
        volume: Float,
        track: JSON,
        queue: [JSON!],
        shuffle: Boolean,
        repeatMode: String,
        repeat_mode: String
    ): JSON!

    sendRemoteCommand(
        command: String!,
        fromDeviceId: ID,
        from_device_id: ID,
        targetDeviceId: ID,
        target_device_id: ID,
        value: Float,
        payload: JSON
    ): JSON!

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
    ): JSON!

    clientQueueAction(
        action: String!,
        trackId: ID,
        track_id: ID,
        trackQuery: String,
        track_query: String,
        tracks: [String!],
        trackIds: [ID!],
        targetDeviceId: ID,
        target_device_id: ID,
        deviceId: ID,
        device_id: ID,
        requesterDeviceId: ID,
        requester_device_id: ID
    ): JSON!

    clientNavigateUi(
        tab: String!,
        targetDeviceId: ID,
        target_device_id: ID,
        deviceId: ID,
        device_id: ID,
        requesterDeviceId: ID,
        requester_device_id: ID
    ): JSON!

    clientSleepTimer(
        minutes: Float!,
        targetDeviceId: ID,
        target_device_id: ID,
        deviceId: ID,
        device_id: ID,
        requesterDeviceId: ID,
        requester_device_id: ID
    ): JSON!
}
"#;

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
        .map(|s| s.trim().to_owned())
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
            return Ok(Some(explicit.unwrap_or_else(|| paired_id.to_owned())));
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

        Ok(explicit)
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
                    ex("Get current cross-device playback state", "query { getPlaybackState }"),
                    ex("Xem trạng thái phát nhạc hiện tại trên các thiết bị", "query { getPlaybackState }"),
                    ex("获取跨设备播放状态", "query { getPlaybackState }"),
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
                    ex("Publish current playback state for sync", "mutation { publishPlaybackState(deviceId: \"web-1\", isPlaying: true) }"),
                    ex("Đồng bộ trạng thái phát nhạc của thiết bị", "mutation { publishPlaybackState(deviceId: \"web-1\", isPlaying: true) }"),
                    ex("发布设备播放状态同步", "mutation { publishPlaybackState(deviceId: \"web-1\", isPlaying: true) }"),
                ],
                "",
                true,
                vec!["deviceId"],
            ),
            op_desc(
                "sendRemoteCommand",
                ProtoOpKind::Mutation,
                SideEffectHint::SeNone,
                "Send Spotify-Connect style playback command (play, pause, next, prev, seek, volume, transfer) to another device.",
                vec![
                    ex("Pause playback on remote active device", "mutation { sendRemoteCommand(command: \"pause\") }"),
                    ex("Điều khiển phát nhạc từ xa sang thiết bị khác", "mutation { sendRemoteCommand(command: \"next\") }"),
                    ex("向其他设备发送远程播放控制命令", "mutation { sendRemoteCommand(command: \"pause\") }"),
                ],
                "",
                true,
                vec!["command"],
            ),
            op_desc(
                "clientPlaybackAction",
                ProtoOpKind::Mutation,
                SideEffectHint::SeNone,
                "Agent SSE tool: send targeted playback control event to the requesting browser or paired client without touching host Mac speakers.",
                vec![
                    ex("Control browser client playback via SSE", "mutation { clientPlaybackAction(action: \"pause\", targetDeviceId: \"web-1\") }"),
                    ex("Điều khiển trình phát trên thiết bị khách qua SSE", "mutation { clientPlaybackAction(action: \"next\", targetDeviceId: \"web-1\") }"),
                    ex("通过SSE控制客户端浏览器播放", "mutation { clientPlaybackAction(action: \"play\", targetDeviceId: \"web-1\") }"),
                ],
                "",
                true,
                vec!["targetDeviceId"],
            ),
            op_desc(
                "clientQueueAction",
                ProtoOpKind::Mutation,
                SideEffectHint::SeNone,
                "Agent SSE tool: inspect or update personal client playback queue via targeted SSE.",
                vec![
                    ex("Show or clear client playback queue via SSE", "mutation { clientQueueAction(action: \"show\", targetDeviceId: \"web-1\") }"),
                    ex("Xem hoặc quản lý hàng đợi phát nhạc cá nhân", "mutation { clientQueueAction(action: \"clear\", targetDeviceId: \"web-1\") }"),
                    ex("查看或操作客户端个人播放队列", "mutation { clientQueueAction(action: \"show\", targetDeviceId: \"web-1\") }"),
                ],
                "",
                true,
                vec!["targetDeviceId"],
            ),
            op_desc(
                "clientNavigateUi",
                ProtoOpKind::Mutation,
                SideEffectHint::SeNone,
                "Agent SSE tool: navigate requesting client UI to a specific tab (home, search, rooms, library, settings, etc.).",
                vec![
                    ex("Navigate client UI to listening rooms tab", "mutation { clientNavigateUi(tab: \"rooms\", targetDeviceId: \"web-1\") }"),
                    ex("Chuyển tab giao diện trên trình duyệt khách", "mutation { clientNavigateUi(tab: \"library\", targetDeviceId: \"web-1\") }"),
                    ex("在客户端界面跳转到指定标签页", "mutation { clientNavigateUi(tab: \"rooms\", targetDeviceId: \"web-1\") }"),
                ],
                "",
                true,
                vec!["tab"],
            ),
            op_desc(
                "clientSleepTimer",
                ProtoOpKind::Mutation,
                SideEffectHint::SeNone,
                "Agent SSE tool: set or cancel sleep timer on the requesting client device via targeted SSE.",
                vec![
                    ex("Set 30-minute sleep timer on client", "mutation { clientSleepTimer(minutes: 30, targetDeviceId: \"web-1\") }"),
                    ex("Hẹn giờ tắt nhạc cho thiết bị khách", "mutation { clientSleepTimer(minutes: 15, targetDeviceId: \"web-1\") }"),
                    ex("为客户端设置睡眠定时关闭", "mutation { clientSleepTimer(minutes: 30, targetDeviceId: \"web-1\") }"),
                ],
                "",
                true,
                vec!["targetDeviceId"],
            ),
        ];

        describe_ok(
            "omni-music-sync",
            Protocol::Custom,
            "sync-v1",
            SDL,
            operations,
            vec!["PlaybackSnapshot", "SyncCommand"],
            "Cross-device playback sync & targeted SSE client controls",
            false,
            false,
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
                let val = serde_json::to_value(snap)
                    .map_err(|e| ngc_invalid(format!("serialize error: {e}")))?;
                ok_json_scalar_stream("getPlaybackState", val)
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
                    self.handles.emit_event("agent-audio-eq", payload);
                    return mutate_ok(
                        json!({
                            "ok": true,
                            "event": "agent-audio-eq",
                            "targetDeviceId": target,
                            "action": eq_action,
                            "target": eq_target
                        }),
                        "",
                    );
                }

                let allowed = [
                    "play",
                    "resume",
                    "pause",
                    "next",
                    "prev",
                    "previous",
                    "seek",
                    "volume",
                    "toggle_shuffle",
                    "cycle_repeat",
                ];
                if !allowed.contains(&action.as_str()) {
                    return Err(ngc_invalid(format!(
                        "unsupported clientPlaybackAction `{action}`"
                    )));
                }
                let value = arg_f64(&args, &["value"]);
                let query = arg_str(&args, &["query"]);

                if request.dry_run {
                    return mutate_dry_run_ok(json!({
                        "wouldEmit": "agent-playback-control",
                        "action": action,
                        "targetDeviceId": target
                    }));
                }

                let payload = if let Some(q) = query.filter(|s| !s.trim().is_empty()) {
                    let found = self
                        .handles
                        .with_db_reader(|conn| crate::db::search_tracks(conn, &q).map_err(|e| e.to_string()))
                        .ok()
                        .and_then(|v| v.into_iter().next());
                    if let Some(track) = found {
                        json!({
                            "action": "play_track",
                            "track": track,
                            "target_device_id": target
                        })
                    } else {
                        json!({
                            "action": action,
                            "query": q,
                            "value": value,
                            "target_device_id": target
                        })
                    }
                } else {
                    json!({
                        "action": action,
                        "value": value,
                        "target_device_id": target
                    })
                };

                self.handles.emit_event("agent-playback-control", payload.clone());
                mutate_ok(
                    json!({
                        "ok": true,
                        "event": "agent-playback-control",
                        "targetDeviceId": target,
                        "payload": payload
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
                            return mutate_ok(
                                json!({
                                    "ok": true,
                                    "scope": "personal",
                                    "targetDeviceId": target,
                                    "queue": queue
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
                            return mutate_ok(
                                json!({
                                    "ok": true,
                                    "scope": "host",
                                    "targetDeviceId": target,
                                    "queue": host_q.unwrap_or_default()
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
                    "clear" | "add" | "play_next" => {
                        if request.dry_run {
                            return mutate_dry_run_ok(json!({
                                "wouldEmit": "agent-queue-control",
                                "action": action,
                                "targetDeviceId": target
                            }));
                        }
                        let mut resolved_tracks = Vec::new();
                        if action != "clear" {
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
                            } else if let Some(q) = arg_str(&args, &["trackQuery", "track_query"]) {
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
                            }
                        }

                        let payload = json!({
                            "action": action,
                            "tracks": resolved_tracks,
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
                let tab = req_str(&args, &["tab"])?;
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
            other => Err(ngc_invalid(format!("unknown sync mutation `{other}`"))),
        }
    }
}
