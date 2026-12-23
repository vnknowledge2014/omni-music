//! `audio` GAP Connector (`TrustTier::T0`, `Protocol::Custom`, 16 operations).
//!
//! Manages Dual-Channel `personal`/`room` `AudioEngine` playback, 10-band EQ presets
//! and track EQ cache, `fingerprintStream`, and `shazamRecognize`/`shazamStop`.

use std::sync::Arc;

use gap_ngc_sdk::connector::{BoxStream, CallScope, Connector, NgcResult};
use gap_proto::ngc::v1::{
    Capabilities, ConnectorDescription, DescribeRequest, DescribeResponse, MetaSummary,
    MutateRequest, MutateResponse, OpKind as ProtoOpKind, Protocol, QueryRequest, QueryResponse,
    SideEffectHint,
};
use serde_json::{Value, json};
use tauri::Manager;

use crate::audio_engine::{AudioChannel, AudioEngine};
use crate::connectors::{
    OmniRuntimeHandles, arg_f32_vec, arg_str, arg_u64, caller_meta_and_sanitize, default_limits,
    ex, mutate_dry_run_ok, mutate_ok, ngc_forbidden, ngc_from_domain_err, ngc_internal,
    ngc_invalid, ok_object_stream, ok_single_object_stream, op_desc, prost_struct_to_map, req_f64,
    req_str, strip_branch, with_op_annotations,
};

const SDL: &str = r#"
type EqPreset {
    id: ID!
    name: String!
    gains: [Float!]!
    is_custom: Boolean!
}

type CachedTrackEq {
    track_id: ID!
    bands: [Float!]!
}

type AudioPlayResult {
    file_path: String!
    local_track_id: ID!
}

type ShazamMatchResult {
    title: String!
    artist: String!
    album: String!
    cover_url: String!
    shazam_url: String!
    isrc: String!
}

type Query {
    getEqPresets: [EqPreset!]!
    getCachedTrackEq(trackId: ID, track_id: ID): CachedTrackEq
}

type Mutation {
    saveEqPreset(name: String, gains: [Float!]): Boolean!
    deleteEqPreset(id: ID): Boolean!
    cacheTrackEq(trackId: ID, track_id: ID, bands: [Float!], gains: [Float!], presetName: String, preset_name: String, source: String): Boolean!
    audioStop(channel: String): Boolean!
    audioPlay(filePath: String, file_path: String, crossfadeDuration: Float, crossfade_duration: Float, startOffset: Float, start_offset: Float, channel: String, playGen: Int, play_gen: Int): AudioPlayResult
    audioPause(channel: String): Boolean!
    audioResume(channel: String): Boolean!
    audioSeek(seconds: Float, channel: String): Boolean!
    audioSetVolume(value: Float, channel: String): Boolean!
    audioSetEqBand(index: Int, gain: Float): Boolean!
    audioSwitchSource(filePath: String, file_path: String, offsetSeconds: Float, offset_seconds: Float, streamVideoId: String, stream_video_id: String, channel: String): Boolean!
    fingerprintStream(videoId: ID, video_id: ID): Boolean!
    shazamRecognize(deviceName: String, device_name: String): ShazamMatchResult
    shazamStop: Boolean!
}
"#;

pub fn compensation_map() -> std::collections::BTreeMap<String, String> {
    let mut map = std::collections::BTreeMap::new();
    map.insert("saveEqPreset".to_owned(), "audio.deleteEqPreset".to_owned());
    map
}

pub struct AudioConnector {
    handles: Arc<OmniRuntimeHandles>,
}

impl AudioConnector {
    #[must_use]
    pub fn new(handles: Arc<OmniRuntimeHandles>) -> Self {
        Self { handles }
    }
}

impl Connector for AudioConnector {
    async fn describe(
        &self,
        _request: DescribeRequest,
        _scope: CallScope,
    ) -> NgcResult<DescribeResponse> {
        let operations = vec![
            op_desc("getEqPresets", ProtoOpKind::Query, SideEffectHint::SeNone, "List saved custom 10-band equalizer presets.", vec![
                ex("list equalizer eq presets", "{ getEqPresets { id name gains } }"),
                ex("xem danh sách cấu hình âm thanh eq preset", "{ getEqPresets { id name gains } }"),
                ex("获取均衡器预设列表", "{ getEqPresets { id name gains } }"),
            ], "", false, vec!["id"]),
            op_desc("getCachedTrackEq", ProtoOpKind::Query, SideEffectHint::SeNone, "Get cached 10-band EQ profile for a specific track.", vec![
                ex("get cached track eq curve", "{ getCachedTrackEq(trackId: \"t1\") { track_id bands } }"),
                ex("lấy eq đã lưu của bài hát", "{ getCachedTrackEq(trackId: \"t1\") { track_id bands } }"),
                ex("获取歌曲缓存的均衡器参数", "{ getCachedTrackEq(trackId: \"t1\") { track_id bands } }"),
            ], "", false, vec![]),
            op_desc("saveEqPreset", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Save a named 10-band EQ preset.", vec![
                ex("save custom eq preset", "mutation { saveEqPreset(name: \"Bass\", gains: [4,3,2,0,0,0,0,0,0,0]) }"),
                ex("lưu cấu hình eq mới", "mutation { saveEqPreset(name: \"Bass\", gains: [4,3,2,0,0,0,0,0,0,0]) }"),
                ex("保存自定义均衡器预设", "mutation { saveEqPreset(name: \"Bass\", gains: [4,3,2,0,0,0,0,0,0,0]) }"),
            ], "audio.deleteEqPreset", true, vec![]),
            op_desc("deleteEqPreset", ProtoOpKind::Mutation, SideEffectHint::SeIrreversible, "Delete a custom EQ preset by ID.", vec![
                ex("delete eq preset", "mutation { deleteEqPreset(id: \"eq1\") }"),
                ex("xoá cấu hình eq preset", "mutation { deleteEqPreset(id: \"eq1\") }"),
                ex("删除均衡器预设", "mutation { deleteEqPreset(id: \"eq1\") }"),
            ], "", true, vec![]),
            op_desc("cacheTrackEq", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Cache computed 10-band EQ values for a track.", vec![
                ex("cache track eq bands", "mutation { cacheTrackEq(trackId: \"t1\", bands: [0,0,0,0,0,0,0,0,0,0]) }"),
                ex("lưu cache eq cho bài hát", "mutation { cacheTrackEq(trackId: \"t1\", bands: [0,0,0,0,0,0,0,0,0,0]) }"),
                ex("缓存歌曲均衡器配置", "mutation { cacheTrackEq(trackId: \"t1\", bands: [0,0,0,0,0,0,0,0,0,0]) }"),
            ], "", true, vec![]),
            with_op_annotations(
                op_desc("audioStop", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Stop audio playback and cancel active stream buffer on channel (personal | room).", vec![
                    ex("stop audio playback speaker", "mutation { audioStop(channel: \"personal\") }"),
                    ex("dừng hẳn phát nhạc trên loa", "mutation { audioStop(channel: \"personal\") }"),
                    ex("停止音频播放", "mutation { audioStop(channel: \"personal\") }"),
                ], "", true, vec![]),
                &[("valid_values.channel", "personal,room")],
            ),
            op_desc("audioPlay", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only start audio playback on personal or room channel.", vec![
                ex("play local or youtube track audio engine", "mutation { audioPlay(filePath: \"/music/a.mp3\", crossfadeDuration: 0.0) { file_path local_track_id } }"),
                ex("phát nhạc trực tiếp trên audio engine máy tính", "mutation { audioPlay(filePath: \"/music/a.mp3\", crossfadeDuration: 0.0) { file_path local_track_id } }"),
                ex("在桌面音频引擎播放曲目", "mutation { audioPlay(filePath: \"/music/a.mp3\", crossfadeDuration: 0.0) { file_path local_track_id } }"),
            ], "", true, vec![]),
            op_desc("audioPause", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only pause audio channel.", vec![
                ex("pause desktop audio", "mutation { audioPause }"),
                ex("tạm dừng nhạc trên máy", "mutation { audioPause }"),
                ex("暂停桌面音频", "mutation { audioPause }"),
            ], "", true, vec![]),
            op_desc("audioResume", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only resume paused audio channel.", vec![
                ex("resume desktop audio", "mutation { audioResume }"),
                ex("tiếp tục phát nhạc trên máy", "mutation { audioResume }"),
                ex("恢复桌面播放", "mutation { audioResume }"),
            ], "", true, vec![]),
            op_desc("audioSeek", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only seek audio channel to position in seconds.", vec![
                ex("seek audio position seconds", "mutation { audioSeek(seconds: 30.0) }"),
                ex("tua nhạc đến giây", "mutation { audioSeek(seconds: 30.0) }"),
                ex("快进音频进度秒", "mutation { audioSeek(seconds: 30.0) }"),
            ], "", true, vec![]),
            op_desc("audioSetVolume", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only set audio channel volume (0-100).", vec![
                ex("set audio speaker volume", "mutation { audioSetVolume(value: 75.0) }"),
                ex("chỉnh âm lượng loa máy tính", "mutation { audioSetVolume(value: 75.0) }"),
                ex("调节桌面音频音量", "mutation { audioSetVolume(value: 75.0) }"),
            ], "", true, vec![]),
            op_desc("audioSetEqBand", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only adjust a single 10-band equalizer gain.", vec![
                ex("set equalizer band gain", "mutation { audioSetEqBand(index: 0, gain: 3.0) }"),
                ex("chỉnh thanh tần số eq band", "mutation { audioSetEqBand(index: 0, gain: 3.0) }"),
                ex("调整均衡器频段增益", "mutation { audioSetEqBand(index: 0, gain: 3.0) }"),
            ], "", true, vec![]),
            op_desc("audioSwitchSource", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only seamless stream-to-local file upgrade on active channel.", vec![
                ex("switch upgrade stream audio source to local", "mutation { audioSwitchSource(filePath: \"/music/a.mp3\", offsetSeconds: 12.0, streamVideoId: \"vid\") }"),
                ex("chuyển đổi mượt nguồn phát stream sang file local", "mutation { audioSwitchSource(filePath: \"/music/a.mp3\", offsetSeconds: 12.0, streamVideoId: \"vid\") }"),
                ex("无缝切换在线流为本地高清音源", "mutation { audioSwitchSource(filePath: \"/music/a.mp3\", offsetSeconds: 12.0, streamVideoId: \"vid\") }"),
            ], "", true, vec![]),
            op_desc("fingerprintStream", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only background Chromaprint matching for a YouTube video.", vec![
                ex("fingerprint match youtube stream", "mutation { fingerprintStream(videoId: \"vid1\") }"),
                ex("nhận dạng vân tay âm thanh stream", "mutation { fingerprintStream(videoId: \"vid1\") }"),
                ex("音频指纹匹配在线视频", "mutation { fingerprintStream(videoId: \"vid1\") }"),
            ], "", true, vec![]),
            op_desc("shazamRecognize", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only capture microphone/system audio to recognize song via Shazam.", vec![
                ex("shazam recognize playing song microphone", "mutation { shazamRecognize { title artist album cover_url shazam_url isrc } }"),
                ex("nhận diện tìm tên bài hát đang nghe shazam", "mutation { shazamRecognize { title artist album cover_url shazam_url isrc } }"),
                ex("听歌识曲识别当前音乐", "mutation { shazamRecognize { title artist album cover_url shazam_url isrc } }"),
            ], "", true, vec![]),
            op_desc("shazamStop", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only cancel ongoing Shazam song recognition.", vec![
                ex("stop cancel shazam recognition", "mutation { shazamStop }"),
                ex("dừng huỷ nhận diện shazam", "mutation { shazamStop }"),
                ex("停止取消听歌识曲", "mutation { shazamStop }"),
            ], "", true, vec![]),
        ];

        Ok(DescribeResponse {
            not_modified: false,
            description: Some(ConnectorDescription {
                connector_id: "omni-music-audio".to_owned(),
                connector_version: "0.1.0".to_owned(),
                ngc_version: "gap/0.1".to_owned(),
                protocol: Protocol::Custom as i32,
                spec_hash: "audio-v1".to_owned(),
                capabilities: Some(Capabilities {
                    dry_run: true,
                    idempotency: true,
                    ..Capabilities::default()
                }),
                limits: Some(default_limits()),
                schema_sdl: crate::connectors::inject_compensate_directives(SDL, &operations),
                operations,
                meta: Some(MetaSummary {
                    node_categories: vec!["EqPreset".to_owned(), "AudioChannel".to_owned()],
                    edge_predicates: Vec::new(),
                    synopsis_hint: "Dual-channel audio playback, EQ, Chromaprint, Shazam".to_owned(),
                }),
                auth: None,
            }),
        })
    }

    async fn query(
        &self,
        request: QueryRequest,
        _scope: CallScope,
    ) -> NgcResult<BoxStream<QueryResponse>> {
        let mut args = prost_struct_to_map(request.arguments.as_ref());
        let _caller = caller_meta_and_sanitize(&mut args)?;
        let op = strip_branch(&request.operation, "audio");

        match op {
            "getEqPresets" => {
                let presets = self
                    .handles
                    .with_db_reader(|conn| {
                        crate::db::get_eq_presets(conn).map_err(|e| e.to_string())
                    })
                    .map_err(ngc_internal)?;
                let rows = presets
                    .into_iter()
                    .filter_map(|p| serde_json::to_value(p).ok())
                    .collect();
                ok_object_stream(rows)
            }
            "getCachedTrackEq" => {
                let track_id = req_str(&args, &["trackId", "track_id"])?;
                let bands = self
                    .handles
                    .with_db_reader(|conn| {
                        crate::db::get_cached_track_eq(conn, &track_id).map_err(|e| e.to_string())
                    })
                    .map_err(ngc_internal)?;
                let row = bands.map(|b| {
                    json!({
                        "track_id": track_id,
                        "bands": b,
                    })
                });
                ok_single_object_stream(row)
            }
            other => Err(ngc_invalid(format!("unknown audio query: {other}"))),
        }
    }

    async fn mutate(
        &self,
        request: MutateRequest,
        _scope: CallScope,
    ) -> NgcResult<MutateResponse> {
        let mut args = prost_struct_to_map(request.arguments.as_ref());
        let caller = caller_meta_and_sanitize(&mut args)?;
        let op = strip_branch(&request.operation, "audio");

        match op {
            "saveEqPreset" => {
                let name = req_str(&args, &["name"])?;
                let gains = arg_f32_vec(&args, &["gains"])
                    .ok_or_else(|| ngc_invalid("gains array is required"))?;
                if gains.len() != 10 {
                    return Err(ngc_invalid(format!(
                        "Gains must contain exactly 10 values, found {}",
                        gains.len()
                    )));
                }
                if request.dry_run {
                    return mutate_dry_run_ok(json!({
                        "wouldSaveEqPreset": name,
                        "gains": gains
                    }));
                }
                let preset_id = self
                    .handles
                    .with_db_conn(|conn| {
                        let id = crate::db::stable_id(&name);
                        crate::db::save_eq_preset(conn, &id, &name, &gains, true)
                            .map_err(|e| e.to_string())?;
                        Ok(id)
                    })
                    .map_err(ngc_from_domain_err)?;
                self.handles.emit_event(
                    "custom_presets_changed",
                    json!({ "action": "save", "id": preset_id, "name": name }),
                );
                mutate_ok(Value::Bool(true), format!("eq:{preset_id}"))
            }
            "deleteEqPreset" => {
                let id = arg_str(&args, &["id", "presetId", "preset_id"])
                    .or_else(|| {
                        arg_str(&args, &["compensationToken", "compensation_token"])
                            .map(|t| t.strip_prefix("eq:").unwrap_or(&t).to_owned())
                            .filter(|s| !s.is_empty())
                    })
                    .or_else(|| {
                        arg_str(&args, &["name"]).map(|n| crate::db::stable_id(&n))
                    })
                    .or_else(|| {
                        args.get("originalArguments")
                            .and_then(Value::as_object)
                            .and_then(|orig| arg_str(orig, &["name"]))
                            .map(|n| crate::db::stable_id(&n))
                    })
                    .ok_or_else(|| ngc_invalid("missing required string argument: id"))?;
                if request.dry_run {
                    return mutate_dry_run_ok(json!({ "wouldDeleteEqPreset": id }));
                }
                self.handles
                    .with_db_conn(|conn| {
                        crate::db::delete_eq_preset(conn, &id).map_err(|e| e.to_string())
                    })
                    .map_err(ngc_from_domain_err)?;
                self.handles.emit_event(
                    "custom_presets_changed",
                    json!({ "action": "delete", "id": id }),
                );
                mutate_ok(Value::Bool(true), "")
            }
            "cacheTrackEq" => {
                let track_id = req_str(&args, &["trackId", "track_id"])?;
                let bands = arg_f32_vec(&args, &["bands", "gains"])
                    .ok_or_else(|| ngc_invalid("bands array is required"))?;
                if bands.len() != 10 {
                    return Err(ngc_invalid(format!(
                        "Bands must contain exactly 10 values, found {}",
                        bands.len()
                    )));
                }
                if request.dry_run {
                    return mutate_dry_run_ok(json!({
                        "wouldCacheTrackEq": track_id,
                        "bands": bands
                    }));
                }
                self.handles
                    .with_db_conn(|conn| {
                        crate::db::cache_track_eq(conn, &track_id, &bands)
                            .map_err(|e| e.to_string())
                    })
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(Value::Bool(true), "")
            }
            "audioStop" => {
                let channel = arg_str(&args, &["channel"]);
                let ch = AudioChannel::from_opt(channel.as_deref());
                if request.dry_run {
                    return mutate_dry_run_ok(json!({
                        "wouldStopAudio": true,
                        "channel": if ch.is_room() { "room" } else { "personal" }
                    }));
                }
                if let Some(ref app) = self.handles.app_handle {
                    if let Some(streamer) = app.try_state::<crate::streamer::StreamerState>() {
                        streamer.abort_channel_download(ch.is_room()).await;
                    } else {
                        self.handles
                            .headless_streamer
                            .abort_channel_download(ch.is_room())
                            .await;
                    }
                    if let Some(engine) = app.try_state::<AudioEngine>() {
                        engine.stop_channel(ch).map_err(ngc_internal)?;
                    }
                } else {
                    self.handles
                        .headless_streamer
                        .abort_channel_download(ch.is_room())
                        .await;
                }
                mutate_ok(Value::Bool(true), "")
            }
            "audioPlay" => {
                if !caller.is_desktop_ipc {
                    return Err(ngc_forbidden("audioPlay is desktop-only"));
                }
                let file_path = req_str(&args, &["filePath", "file_path"])?;
                let crossfade = req_f64(&args, &["crossfadeDuration", "crossfade_duration"])
                    .unwrap_or(0.0);
                let start_offset =
                    crate::connectors::arg_f64(&args, &["startOffset", "start_offset"]);
                let channel = arg_str(&args, &["channel"]);
                let play_gen = arg_u64(&args, &["playGen", "play_gen"]);
                if request.dry_run {
                    return mutate_dry_run_ok(json!({
                        "wouldPlay": file_path,
                        "channel": channel.unwrap_or_else(|| "personal".to_owned())
                    }));
                }
                let Some(ref app) = self.handles.app_handle else {
                    return Err(ngc_invalid("AudioEngine requires desktop runtime"));
                };
                let engine = app
                    .try_state::<AudioEngine>()
                    .ok_or_else(|| ngc_internal("AudioEngine unavailable"))?;
                let streamer = app
                    .try_state::<crate::streamer::StreamerState>()
                    .ok_or_else(|| ngc_internal("StreamerState unavailable"))?;
                let upgraded = crate::commands::audio::audio_play(
                    engine,
                    streamer,
                    app.clone(),
                    file_path,
                    crossfade,
                    start_offset,
                    channel,
                    play_gen,
                )
                .await
                .map_err(ngc_from_domain_err)?;
                let val = upgraded
                    .map(|u| serde_json::to_value(u).map_err(|e| ngc_internal(e.to_string())))
                    .transpose()?
                    .unwrap_or(Value::Null);
                mutate_ok(val, "")
            }
            "audioPause" => {
                if !caller.is_desktop_ipc {
                    return Err(ngc_forbidden("audioPause is desktop-only"));
                }
                let ch = AudioChannel::from_opt(arg_str(&args, &["channel"]).as_deref());
                if request.dry_run {
                    return mutate_dry_run_ok(json!({
                        "wouldPause": if ch.is_room() { "room" } else { "personal" }
                    }));
                }
                let Some(ref app) = self.handles.app_handle else {
                    return Err(ngc_invalid("AudioEngine requires desktop runtime"));
                };
                let engine = app
                    .try_state::<AudioEngine>()
                    .ok_or_else(|| ngc_internal("AudioEngine unavailable"))?;
                engine.pause_channel(ch).map_err(ngc_internal)?;
                mutate_ok(Value::Bool(true), "")
            }
            "audioResume" => {
                if !caller.is_desktop_ipc {
                    return Err(ngc_forbidden("audioResume is desktop-only"));
                }
                let ch = AudioChannel::from_opt(arg_str(&args, &["channel"]).as_deref());
                if request.dry_run {
                    return mutate_dry_run_ok(json!({
                        "wouldResume": if ch.is_room() { "room" } else { "personal" }
                    }));
                }
                let Some(ref app) = self.handles.app_handle else {
                    return Err(ngc_invalid("AudioEngine requires desktop runtime"));
                };
                let engine = app
                    .try_state::<AudioEngine>()
                    .ok_or_else(|| ngc_internal("AudioEngine unavailable"))?;
                engine.resume_channel(ch).map_err(ngc_internal)?;
                mutate_ok(Value::Bool(true), "")
            }
            "audioSeek" => {
                if !caller.is_desktop_ipc {
                    return Err(ngc_forbidden("audioSeek is desktop-only"));
                }
                let seconds = req_f64(&args, &["seconds"])?;
                let ch = AudioChannel::from_opt(arg_str(&args, &["channel"]).as_deref());
                if request.dry_run {
                    return mutate_dry_run_ok(json!({
                        "wouldSeekSeconds": seconds,
                        "channel": if ch.is_room() { "room" } else { "personal" }
                    }));
                }
                let Some(ref app) = self.handles.app_handle else {
                    return Err(ngc_invalid("AudioEngine requires desktop runtime"));
                };
                let engine = app
                    .try_state::<AudioEngine>()
                    .ok_or_else(|| ngc_internal("AudioEngine unavailable"))?;
                engine.seek_channel(ch, seconds).map_err(ngc_internal)?;
                mutate_ok(Value::Bool(true), "")
            }
            "audioSetVolume" => {
                if !caller.is_desktop_ipc {
                    return Err(ngc_forbidden("audioSetVolume is desktop-only"));
                }
                let value = req_f64(&args, &["value"])?;
                let ch = AudioChannel::from_opt(arg_str(&args, &["channel"]).as_deref());
                if request.dry_run {
                    return mutate_dry_run_ok(json!({
                        "wouldSetVolume": value,
                        "channel": if ch.is_room() { "room" } else { "personal" }
                    }));
                }
                let Some(ref app) = self.handles.app_handle else {
                    return Err(ngc_invalid("AudioEngine requires desktop runtime"));
                };
                let engine = app
                    .try_state::<AudioEngine>()
                    .ok_or_else(|| ngc_internal("AudioEngine unavailable"))?;
                engine
                    .set_volume_channel(ch, (value / 100.0) as f32)
                    .map_err(ngc_internal)?;
                mutate_ok(Value::Bool(true), "")
            }
            "audioSetEqBand" => {
                if !caller.is_desktop_ipc {
                    return Err(ngc_forbidden("audioSetEqBand is desktop-only"));
                }
                let index = crate::connectors::arg_usize(&args, &["index"])
                    .ok_or_else(|| ngc_invalid("index is required"))?;
                let gain = req_f64(&args, &["gain"])?;
                if request.dry_run {
                    return mutate_dry_run_ok(json!({
                        "wouldSetEqBand": index,
                        "gain": gain
                    }));
                }
                let Some(ref app) = self.handles.app_handle else {
                    return Err(ngc_invalid("AudioEngine requires desktop runtime"));
                };
                let engine = app
                    .try_state::<AudioEngine>()
                    .ok_or_else(|| ngc_internal("AudioEngine unavailable"))?;
                engine.set_eq_band(index, gain as f32);
                mutate_ok(Value::Bool(true), "")
            }
            "audioSwitchSource" => {
                if !caller.is_desktop_ipc {
                    return Err(ngc_forbidden("audioSwitchSource is desktop-only"));
                }
                let file_path = req_str(&args, &["filePath", "file_path"])?;
                let offset_seconds = req_f64(&args, &["offsetSeconds", "offset_seconds"])?;
                let stream_video_id = req_str(&args, &["streamVideoId", "stream_video_id"])?;
                let channel = arg_str(&args, &["channel"]);
                if request.dry_run {
                    return mutate_dry_run_ok(json!({
                        "wouldSwitchSource": file_path,
                        "streamVideoId": stream_video_id
                    }));
                }
                let Some(ref app) = self.handles.app_handle else {
                    return Err(ngc_invalid("AudioEngine requires desktop runtime"));
                };
                let engine = app
                    .try_state::<AudioEngine>()
                    .ok_or_else(|| ngc_internal("AudioEngine unavailable"))?;
                let streamer = app
                    .try_state::<crate::streamer::StreamerState>()
                    .ok_or_else(|| ngc_internal("StreamerState unavailable"))?;
                crate::commands::audio::audio_switch_source(
                    engine,
                    streamer,
                    file_path,
                    offset_seconds,
                    stream_video_id,
                    channel,
                )
                .await
                .map_err(ngc_from_domain_err)?;
                mutate_ok(Value::Bool(true), "")
            }
            "fingerprintStream" => {
                if !caller.is_desktop_ipc {
                    return Err(ngc_forbidden("fingerprintStream is desktop-only"));
                }
                let video_id = req_str(&args, &["videoId", "video_id"])?;
                if request.dry_run {
                    return mutate_dry_run_ok(json!({ "wouldFingerprintStream": video_id }));
                }
                let Some(ref app) = self.handles.app_handle else {
                    return Err(ngc_invalid("fingerprintStream requires desktop runtime"));
                };
                crate::worker::fingerprint_stream(app.clone(), video_id)
                    .await
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(Value::Bool(true), "")
            }
            "shazamRecognize" => {
                if !caller.is_desktop_ipc {
                    return Err(ngc_forbidden("shazamRecognize is desktop-only"));
                }
                if request.dry_run {
                    return mutate_dry_run_ok(json!({ "wouldRunShazam": true }));
                }
                let Some(ref app) = self.handles.app_handle else {
                    return Err(ngc_invalid("shazamRecognize requires desktop runtime"));
                };
                let device_name = arg_str(&args, &["deviceName", "device_name"])
                    .filter(|s| !s.trim().is_empty());
                let res = crate::shazam::shazam_recognize(app.clone(), device_name)
                    .await
                    .map_err(ngc_from_domain_err)?;
                let val = res
                    .map(|r| serde_json::to_value(r).map_err(|e| ngc_internal(e.to_string())))
                    .transpose()?
                    .unwrap_or(Value::Null);
                mutate_ok(val, "")
            }
            "shazamStop" => {
                if !caller.is_desktop_ipc {
                    return Err(ngc_forbidden("shazamStop is desktop-only"));
                }
                if request.dry_run {
                    return mutate_dry_run_ok(json!({ "wouldStopShazam": true }));
                }
                crate::shazam::shazam_stop().map_err(ngc_from_domain_err)?;
                mutate_ok(Value::Bool(true), "")
            }
            other => Err(ngc_invalid(format!("unknown audio mutation: {other}"))),
        }
    }
}
