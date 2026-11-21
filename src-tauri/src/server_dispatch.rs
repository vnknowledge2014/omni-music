//! Maps an HTTP command name + JSON arguments onto the same functions the
//! Tauri IPC layer calls.
//!
//! Deliberately a hand-written `match` rather than a macro: every command that
//! becomes reachable from a browser should be a visible, reviewable line. The
//! allowlist in `server::EXPOSED_COMMANDS` gates which ones are routed here at
//! all; this module then adapts the arguments.

use serde_json::{json, Map as JsonMap, Value};
use tauri::{AppHandle, Manager};

use crate::db::{self, DbState};
use crate::gap_gateway::caller_ctx::OmniCallerCtx;
use crate::gap_gateway::engine::OmniGapEngine;
use crate::gap_gateway::ipc::execute_gap_graphql;

fn camel_to_snake_str(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 4);
    for (idx, ch) in input.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if idx > 0 {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

fn legacy_cmd_to_gap_op(cmd: &str) -> Result<(&'static str, &'static str), String> {
    match cmd {
        "get_tracks" => Ok(("query", "getTracks")),
        "search_tracks" => Ok(("query", "searchTracks")),
        "get_tracks_by_genre" => Ok(("query", "getTracksByGenre")),
        "get_genres" => Ok(("query", "getGenres")),
        "get_albums" => Ok(("query", "getAlbums")),
        "get_album_tracks" => Ok(("query", "getAlbumTracks")),
        "get_artists" => Ok(("query", "getArtists")),
        "get_artist_tracks" => Ok(("query", "getArtistTracks")),
        "get_playlists" => Ok(("query", "getPlaylists")),
        "get_playlist_tracks" => Ok(("query", "getPlaylistTracks")),
        "get_favorite_tracks" => Ok(("query", "getFavoriteTracks")),
        "get_playback_history" => Ok(("query", "getPlaybackHistory")),
        "get_daily_mix" => Ok(("query", "getDailyMix")),
        "get_focus_space" => Ok(("query", "getFocusSpace")),
        "get_workout_space" => Ok(("query", "getWorkoutSpace")),
        "get_relax_space" => Ok(("query", "getRelaxSpace")),
        "get_similar_track" => Ok(("query", "getSimilarTrack")),
        "get_library_folders" => Ok(("query", "getLibraryFolders")),
        "get_eq_presets" => Ok(("query", "getEqPresets")),
        "get_cached_track_eq" => Ok(("query", "getCachedTrackEq")),
        "get_agent_memories" => Ok(("query", "getAgentMemories")),
        "global_search" => Ok(("query", "globalSearch")),
        "create_playlist" => Ok(("mutation", "createPlaylist")),
        "update_playlist" => Ok(("mutation", "updatePlaylist")),
        "delete_playlist" => Ok(("mutation", "deletePlaylist")),
        "add_track_to_playlist" => Ok(("mutation", "addTrackToPlaylist")),
        "remove_track_from_playlist" => Ok(("mutation", "removeTrackFromPlaylist")),
        "toggle_favorite" => Ok(("mutation", "toggleFavorite")),
        "increment_play_count" => Ok(("mutation", "incrementPlayCount")),
        "batch_edit_metadata" => Ok(("mutation", "batchEditMetadata")),
        "add_agent_memory" => Ok(("mutation", "addAgentMemory")),
        "delete_agent_memory" => Ok(("mutation", "deleteAgentMemory")),
        "clear_agent_memories" => Ok(("mutation", "clearAgentMemories")),
        "save_eq_preset" => Ok(("mutation", "saveEqPreset")),
        "delete_eq_preset" => Ok(("mutation", "deleteEqPreset")),
        "cache_track_eq" => Ok(("mutation", "cacheTrackEq")),
        "undo_last_agent_action" => Ok(("mutation", "undoLastAgentAction")),
        "save_track_lyrics" => Ok(("mutation", "saveTrackLyrics")),
        "search_youtube" => Ok(("query", "searchYoutube")),
        "youtube_mix" => Ok(("query", "youtubeMix")),
        "download_youtube" => Ok(("mutation", "downloadYoutube")),
        "fetch_lyrics" => Ok(("query", "fetchLyrics")),
        "insert_stream_track" => Ok(("mutation", "insertStreamTrack")),
        "agent_chat" => Ok(("mutation", "agentChat")),
        "get_chat_session" => Ok(("query", "getChatSession")),
        "list_chat_sessions" => Ok(("query", "listChatSessions")),
        "delete_chat_session" => Ok(("mutation", "deleteChatSession")),
        "get_session_trajectory" => Ok(("query", "getSessionTrajectory")),
        "save_agent_message" => Ok(("mutation", "saveAgentMessage")),
        "analyze_track" => Ok(("query", "analyzeTrack")),
        "analyze_eq" => Ok(("query", "analyzeEq")),
        "get_agent_settings" => Ok(("query", "getAgentSettings")),
        "set_agent_settings" => Ok(("mutation", "setAgentSettings")),
        "publish_playback_state" => Ok(("mutation", "publishPlaybackState")),
        "get_playback_state" => Ok(("query", "getPlaybackState")),
        "send_remote_command" => Ok(("mutation", "sendRemoteCommand")),
        "audio_stop" => Ok(("mutation", "audioStop")),
        "revoke_paired_device_cmd" => Ok(("mutation", "revokePairedDeviceCmd")),
        "room_create" => Ok(("mutation", "roomCreate")),
        "room_update" => Ok(("mutation", "roomUpdate")),
        "room_delete" => Ok(("mutation", "roomDelete")),
        "room_list" => Ok(("query", "roomList")),
        "room_get" => Ok(("query", "roomGet")),
        "room_join" => Ok(("mutation", "roomJoin")),
        "room_leave" => Ok(("mutation", "roomLeave")),
        "room_kick" => Ok(("mutation", "roomKick")),
        "room_set_role" => Ok(("mutation", "roomSetRole")),
        "room_play" => Ok(("mutation", "roomPlay")),
        "room_playback_ready" => Ok(("mutation", "roomPlaybackReady")),
        "room_pause" => Ok(("mutation", "roomPause")),
        "room_skip" => Ok(("mutation", "roomSkip")),
        "room_previous" => Ok(("mutation", "roomPrevious")),
        "room_seek" => Ok(("mutation", "roomSeek")),
        "room_set_volume" => Ok(("mutation", "roomSetVolume")),
        "room_queue_add" => Ok(("mutation", "roomQueueAdd")),
        "room_queue_remove" => Ok(("mutation", "roomQueueRemove")),
        "room_queue_reorder" => Ok(("mutation", "roomQueueReorder")),
        "room_queue_clear" => Ok(("mutation", "roomQueueClear")),
        "room_queue_add_playlist" => Ok(("mutation", "roomQueueAddPlaylist")),
        "get_auth_info" => Ok(("query", "getAuthInfo")),
        "get_room_share_info" => Ok(("query", "getRoomShareInfo")),
        "room_heartbeat" => Ok(("mutation", "roomHeartbeat")),
        "room_set_repeat" => Ok(("mutation", "roomSetRepeat")),
        "room_queue_add_batch" => Ok(("mutation", "roomQueueAddBatch")),
        "room_transfer_ownership" => Ok(("mutation", "roomTransferOwnership")),
        "room_save_as_playlist" => Ok(("mutation", "roomSaveAsPlaylist")),
        "room_request_add" => Ok(("mutation", "roomRequestAdd")),
        "room_request_list" => Ok(("query", "roomRequestList")),
        "room_request_vote" => Ok(("mutation", "roomRequestVote")),
        "room_request_approve" => Ok(("mutation", "roomRequestApprove")),
        "room_request_reject" => Ok(("mutation", "roomRequestReject")),
        "room_request_remove" => Ok(("mutation", "roomRequestRemove")),
        "room_report" => Ok(("mutation", "roomReport")),
        other => Err(format!("command '{}' has no GAP HTTP adapter", other)),
    }
}

fn should_skip_legacy_subfield(parent_type: &str, field_name: &str) -> bool {
    matches!(
        (parent_type, field_name),
        ("library_Track", "lyrics" | "cachedEq" | "memories")
            | ("library_Album", "tracks")
            | ("library_Artist", "tracks")
            | ("library_Playlist", "tracks")
    )
}

fn build_selection_for_type(
    schema: &apollo_compiler::Schema,
    type_name: &str,
    depth: usize,
) -> Option<String> {
    if depth > 4 {
        return None;
    }
    let Some(apollo_compiler::schema::ExtendedType::Object(obj)) = schema.types.get(type_name)
    else {
        return None;
    };

    let mut parts = Vec::new();
    for (fname, fdef) in &obj.fields {
        let fname_str = fname.as_str();
        if fname_str.starts_with("__") || should_skip_legacy_subfield(type_name, fname_str) {
            continue;
        }
        let child_type = fdef.ty.inner_named_type().as_str();
        if matches!(
            schema.types.get(child_type),
            Some(apollo_compiler::schema::ExtendedType::Object(_))
        ) {
            if let Some(sub_sel) = build_selection_for_type(schema, child_type, depth + 1) {
                parts.push(format!("{fname_str} {sub_sel}"));
            }
        } else {
            parts.push(fname_str.to_owned());
        }
    }

    if parts.is_empty() {
        None
    } else {
        Some(format!("{{ {} }}", parts.join(" ")))
    }
}

fn extract_legacy_arg_value(
    args_map: &JsonMap<String, Value>,
    sdl_arg_name: &str,
    cmd: &str,
) -> Option<Value> {
    if let Some(v) = args_map.get(sdl_arg_name) {
        if !v.is_null() {
            return Some(v.clone());
        }
    }
    let snake = camel_to_snake_str(sdl_arg_name);
    if snake != sdl_arg_name {
        if let Some(v) = args_map.get(&snake) {
            if !v.is_null() {
                return Some(v.clone());
            }
        }
    }
    match (cmd, sdl_arg_name) {
        ("agent_chat", "prompt") => args_map
            .get("prompt")
            .or_else(|| args_map.get("message"))
            .filter(|v| !v.is_null())
            .cloned(),
        ("add_agent_memory", "memoryType") => args_map
            .get("memoryType")
            .or_else(|| args_map.get("memory_type"))
            .or_else(|| args_map.get("type"))
            .filter(|v| !v.is_null())
            .cloned(),
        ("cache_track_eq", "gains") => args_map
            .get("gains")
            .or_else(|| args_map.get("bands"))
            .filter(|v| !v.is_null())
            .cloned(),
        ("room_report", "reporterName") => args_map
            .get("reporterName")
            .or_else(|| args_map.get("reporter_name"))
            .or_else(|| args_map.get("deviceName"))
            .or_else(|| args_map.get("device_name"))
            .filter(|v| !v.is_null())
            .cloned(),
        ("toggle_favorite" | "increment_play_count" | "get_similar_track", "trackId") => {
            args_map.get("id").filter(|v| !v.is_null()).cloned()
        }
        ("revoke_paired_device_cmd", "id") => args_map
            .get("deviceId")
            .or_else(|| args_map.get("device_id"))
            .filter(|v| !v.is_null())
            .cloned(),
        ("publish_playback_state", "snapshot") => {
            args_map.get("state").filter(|v| !v.is_null()).cloned()
        }
        ("room_seek", "seconds") => Some(json!(0.0)),
        ("room_set_volume", "value") => Some(json!(80.0)),
        ("room_queue_remove", "position") => Some(json!(0)),
        ("room_queue_reorder", "from" | "to") => Some(json!(0)),
        _ => None,
    }
}

fn format_apollo_ast_type(ty: &apollo_compiler::ast::Type) -> String {
    match ty {
        apollo_compiler::ast::Type::Named(name) => name.as_str().to_owned(),
        apollo_compiler::ast::Type::NonNullNamed(name) => format!("{}!", name.as_str()),
        apollo_compiler::ast::Type::List(inner) => format!("[{}]", format_apollo_ast_type(inner)),
        apollo_compiler::ast::Type::NonNullList(inner) => {
            format!("[{}]!", format_apollo_ast_type(inner))
        }
    }
}

/// Bridges HTTP `POST /api/command/{cmd}` calls through [`OmniGapEngine`] inside `OMNI_CALLER_CTX`.
pub async fn dispatch_via_gap(
    engine: &OmniGapEngine,
    caller: OmniCallerCtx,
    cmd: &str,
    args: Value,
) -> Result<Value, String> {
    let (op_kind, gql_field) = legacy_cmd_to_gap_op(cmd)?;
    let snapshot = engine.pin_snapshot();
    let root_name = if op_kind == "mutation" {
        "Mutation"
    } else {
        "Query"
    };
    let field_def = match snapshot.schema.types.get(root_name) {
        Some(apollo_compiler::schema::ExtendedType::Object(obj)) => obj
            .fields
            .get(gql_field)
            .ok_or_else(|| format!("GAP schema missing `{root_name}.{gql_field}`"))?,
        _ => return Err(format!("GAP schema missing root `{root_name}`")),
    };

    let empty_map = JsonMap::new();
    let args_map = args.as_object().unwrap_or(&empty_map);

    let mut var_decls = Vec::new();
    let mut call_args = Vec::new();
    let mut vars = JsonMap::new();

    for (idx, input_val) in field_def.arguments.iter().enumerate() {
        let arg_name = input_val.name.as_str();
        let val_opt = extract_legacy_arg_value(args_map, arg_name, cmd).or_else(|| {
            if matches!(input_val.ty.as_ref(), apollo_compiler::ast::Type::NonNullNamed(_))
                && matches!(input_val.ty.inner_named_type().as_str(), "String" | "ID")
            {
                Some(Value::String(String::new()))
            } else {
                None
            }
        });

        if let Some(val) = val_opt {
            let var_name = format!("v{idx}");
            let ty_str = format_apollo_ast_type(input_val.ty.as_ref());
            var_decls.push(format!("${var_name}: {ty_str}"));
            call_args.push(format!("{arg_name}: ${var_name}"));
            vars.insert(var_name, val);
        }
    }

    let decl_str = if var_decls.is_empty() {
        String::new()
    } else {
        format!("({})", var_decls.join(", "))
    };
    let call_str = if call_args.is_empty() {
        String::new()
    } else {
        format!("({})", call_args.join(", "))
    };
    let sel_str = build_selection_for_type(
        &snapshot.schema,
        field_def.ty.inner_named_type().as_str(),
        0,
    )
    .map(|s| format!(" {s}"))
    .unwrap_or_default();

    let document = format!("{op_kind} {decl_str}{{ res: {gql_field}{call_str}{sel_str} }}");
    let resp = execute_gap_graphql(
        engine,
        caller,
        false,
        Some(document),
        None,
        if vars.is_empty() { None } else { Some(vars) },
        None,
        None,
    )
    .await;

    if let Some(first_err) = resp.errors.into_iter().next() {
        let code = first_err.code();
        let msg = first_err.message().to_owned();
        if code == gap_core::error::ErrorCode::Forbidden {
            if msg.starts_with("403") {
                return Err(msg);
            }
            return Err(format!("403: {msg}"));
        }
        if code == gap_core::error::ErrorCode::RateLimited {
            if msg.starts_with("429") {
                return Err(msg);
            }
            return Err(format!("429: {msg}"));
        }
        return Err(msg);
    }

    let mut raw = resp
        .data
        .as_ref()
        .and_then(|d| d.get("res"))
        .cloned()
        .unwrap_or(Value::Null);

    match cmd {
        "agent_chat" => {
            if let Some(reply) = raw.get("reply").cloned() {
                return Ok(reply);
            }
        }
        "analyze_track" => {
            if let Some(analysis) = raw.get("analysis").cloned() {
                return Ok(analysis);
            }
        }
        "download_youtube" => {
            if let Some(msg) = raw.get("message").filter(|v| v.is_string()).cloned() {
                return Ok(msg);
            }
        }
        "global_search" => {
            if let Some(obj) = raw.as_object_mut() {
                if !obj.contains_key("library_tracks") {
                    if let Some(local) = obj.remove("local_tracks") {
                        obj.insert("library_tracks".to_owned(), local);
                    }
                }
            }
        }
        "insert_stream_track" => {
            if let Some(id) = raw.get("id").cloned() {
                return Ok(id);
            }
        }
        "room_get" => {
            if let Some(pb) = raw.get_mut("playback").and_then(Value::as_object_mut) {
                if let Some(tid) = pb.get("trackId").cloned() {
                    pb.entry("track_id").or_insert(tid);
                }
            }
        }
        _ => {}
    }

    Ok(raw)
}

/// Pull a string argument, accepting both camelCase (what the JS client sends)
/// and snake_case (the Rust parameter name).
fn s(args: &Value, camel: &str, snake: &str) -> String {
    args.get(camel)
        .or_else(|| args.get(snake))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

fn opt_s(args: &Value, camel: &str, snake: &str) -> Option<String> {
    args.get(camel)
        .or_else(|| args.get(snake))
        .and_then(|v| v.as_str())
        .map(|v| v.to_string())
}

fn u32_arg(args: &Value, camel: &str, snake: &str) -> u32 {
    args.get(camel)
        .or_else(|| args.get(snake))
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32
}

fn to_value<T: serde::Serialize>(v: T) -> Result<Value, String> {
    serde_json::to_value(v).map_err(|e| e.to_string())
}

fn db_state(app: &AppHandle) -> Result<tauri::State<'_, DbState>, String> {
    app.try_state::<DbState>()
        .ok_or_else(|| "Database not ready".to_string())
}

fn room_state(app: &AppHandle) -> Result<tauri::State<'_, crate::room::RoomState>, String> {
    app.try_state::<crate::room::RoomState>()
        .ok_or_else(|| "Room state not ready".to_string())
}

/// Synchronous HTTP command adapters executed on Tokio's blocking pool so slow
/// SQLite locks, filesystem reads, or synchronous cover downloads never stall
/// `omni-http-api` async worker threads.
fn dispatch_sync(app: &AppHandle, cmd: &str, args: Value) -> Result<Value, String> {
    let db = || db_state(app);
    let room_st = || room_state(app);

    match cmd {
        // ── read-only library queries ────────────────────────────────
        "get_tracks" => {
            let st = db()?;
            let conn = st.reader().map_err(|e| e.to_string())?;
            to_value(db::get_all_tracks(&conn).map_err(|e| e.to_string())?)
        }
        "search_tracks" => {
            let st = db()?;
            let conn = st.reader().map_err(|e| e.to_string())?;
            to_value(
                db::search_tracks(&conn, &s(&args, "query", "query")).map_err(|e| e.to_string())?,
            )
        }
        "get_tracks_by_genre" => {
            let st = db()?;
            let conn = st.reader().map_err(|e| e.to_string())?;
            to_value(
                db::get_tracks_by_genre(&conn, &s(&args, "genre", "genre"))
                    .map_err(|e| e.to_string())?,
            )
        }
        "get_genres" => {
            let st = db()?;
            let conn = st.reader().map_err(|e| e.to_string())?;
            to_value(db::get_genres(&conn).map_err(|e| e.to_string())?)
        }
        "get_albums" => {
            let st = db()?;
            let conn = st.reader().map_err(|e| e.to_string())?;
            to_value(db::get_albums(&conn).map_err(|e| e.to_string())?)
        }
        "get_album_tracks" => {
            let st = db()?;
            let conn = st.reader().map_err(|e| e.to_string())?;
            to_value(
                db::get_album_tracks(&conn, &s(&args, "albumId", "album_id"))
                    .map_err(|e| e.to_string())?,
            )
        }
        "get_artists" => {
            let st = db()?;
            let conn = st.reader().map_err(|e| e.to_string())?;
            to_value(db::get_artists(&conn).map_err(|e| e.to_string())?)
        }
        "get_artist_tracks" => {
            let st = db()?;
            let conn = st.reader().map_err(|e| e.to_string())?;
            to_value(
                db::get_artist_tracks(&conn, &s(&args, "artistId", "artist_id"))
                    .map_err(|e| e.to_string())?,
            )
        }
        "get_playlists" => {
            let st = db()?;
            let conn = st.reader().map_err(|e| e.to_string())?;
            to_value(db::get_playlists(&conn).map_err(|e| e.to_string())?)
        }
        "get_playlist_tracks" => {
            let st = db()?;
            let conn = st.reader().map_err(|e| e.to_string())?;
            to_value(
                db::get_playlist_tracks(&conn, &s(&args, "playlistId", "playlist_id"))
                    .map_err(|e| e.to_string())?,
            )
        }
        "get_favorite_tracks" => {
            let st = db()?;
            let conn = st.reader().map_err(|e| e.to_string())?;
            to_value(db::get_favorite_tracks(&conn).map_err(|e| e.to_string())?)
        }
        "get_playback_history" => {
            let st = db()?;
            let conn = st.reader().map_err(|e| e.to_string())?;
            to_value(db::get_playback_history(&conn).map_err(|e| e.to_string())?)
        }
        "get_daily_mix" => {
            let st = db()?;
            let conn = st.reader().map_err(|e| e.to_string())?;
            to_value(db::get_daily_mix(&conn).map_err(|e| e.to_string())?)
        }
        "get_focus_space" => {
            let st = db()?;
            let conn = st.reader().map_err(|e| e.to_string())?;
            to_value(db::get_focus_space(&conn).map_err(|e| e.to_string())?)
        }
        "get_workout_space" => {
            let st = db()?;
            let conn = st.reader().map_err(|e| e.to_string())?;
            to_value(db::get_workout_space(&conn).map_err(|e| e.to_string())?)
        }
        "get_relax_space" => {
            let st = db()?;
            let conn = st.reader().map_err(|e| e.to_string())?;
            to_value(db::get_relax_space(&conn).map_err(|e| e.to_string())?)
        }
        "get_similar_track" => {
            let st = db()?;
            let conn = st.reader().map_err(|e| e.to_string())?;
            to_value(
                db::get_similar_track(&conn, &s(&args, "trackId", "track_id"))
                    .map_err(|e| e.to_string())?,
            )
        }
        "get_library_folders" => {
            let st = db()?;
            let conn = st.reader().map_err(|e| e.to_string())?;
            to_value(db::get_library_folders(&conn).map_err(|e| e.to_string())?)
        }
        "get_eq_presets" => {
            let st = db()?;
            let conn = st.reader().map_err(|e| e.to_string())?;
            to_value(db::get_eq_presets(&conn).map_err(|e| e.to_string())?)
        }
        "get_cached_track_eq" => {
            let st = db()?;
            let conn = st.reader().map_err(|e| e.to_string())?;
            to_value(
                db::get_cached_track_eq(&conn, &s(&args, "trackId", "track_id"))
                    .map_err(|e| e.to_string())?,
            )
        }
        "get_agent_memories" => {
            if args.get("_is_guest_token").and_then(|v| v.as_bool()) == Some(true) {
                return Ok(json!([]));
            }
            let st = db()?;
            let conn = st.reader().map_err(|e| e.to_string())?;
            to_value(db::get_all_agent_memories(&conn).map_err(|e| e.to_string())?)
        }

        // ── mutations ────────────────────────────────────────────────
        "create_playlist" => {
            let st = db()?;
            crate::commands::playlist::create_playlist(
                app.clone(),
                st,
                s(&args, "name", "name"),
                opt_s(&args, "description", "description"),
                opt_s(&args, "coverUrl", "cover_url"),
            )?;
            Ok(json!(null))
        }
        "update_playlist" => {
            let st = db()?;
            crate::commands::playlist::update_playlist(
                app.clone(),
                st,
                s(&args, "id", "id"),
                s(&args, "name", "name"),
                opt_s(&args, "description", "description"),
                opt_s(&args, "coverUrl", "cover_url"),
            )?;
            Ok(json!(null))
        }
        "delete_playlist" => {
            let st = db()?;
            crate::commands::playlist::delete_playlist(
                app.clone(),
                st,
                s(&args, "playlistId", "playlist_id"),
            )?;
            Ok(json!(null))
        }
        "add_track_to_playlist" => {
            let st = db()?;
            crate::commands::playlist::add_track_to_playlist(
                app.clone(),
                st,
                s(&args, "playlistId", "playlist_id"),
                s(&args, "trackId", "track_id"),
            )?;
            Ok(json!(null))
        }
        "remove_track_from_playlist" => {
            let st = db()?;
            crate::commands::playlist::remove_track_from_playlist(
                app.clone(),
                st,
                s(&args, "playlistId", "playlist_id"),
                u32_arg(&args, "position", "position"),
            )?;
            Ok(json!(null))
        }
        "toggle_favorite" => {
            let st = db()?;
            crate::commands::playlist::toggle_favorite(
                app.clone(),
                st,
                s(&args, "trackId", "track_id"),
            )?;
            Ok(json!(null))
        }
        "increment_play_count" => {
            let st = db()?;
            crate::commands::playlist::increment_play_count(st, s(&args, "trackId", "track_id"))?;
            Ok(json!(null))
        }
        "batch_edit_metadata" => {
            let st = db()?;
            let ids: Vec<String> = args
                .get("trackIds")
                .or_else(|| args.get("track_ids"))
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            crate::commands::library::batch_edit_metadata(
                st,
                ids,
                opt_s(&args, "artist", "artist"),
                opt_s(&args, "album", "album"),
                opt_s(&args, "genre", "genre"),
            )?;
            Ok(json!(null))
        }
        "add_agent_memory" => {
            let st = db()?;
            crate::commands::memory::add_agent_memory(
                st,
                s(&args, "memoryType", "memory_type"),
                s(&args, "content", "content"),
            )?;
            Ok(json!(null))
        }
        "delete_agent_memory" => {
            let st = db()?;
            crate::commands::memory::delete_agent_memory(st, s(&args, "id", "id"))?;
            Ok(json!(null))
        }
        "clear_agent_memories" => {
            let st = db()?;
            crate::commands::memory::clear_agent_memories(st)?;
            Ok(json!(null))
        }
        "save_eq_preset" => {
            let gains: Vec<f32> = args
                .get("gains")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_f64())
                        .map(|f| f as f32)
                        .collect()
                })
                .unwrap_or_default();
            crate::commands::audio::save_eq_preset(app.clone(), s(&args, "name", "name"), gains)?;
            Ok(json!(null))
        }
        "delete_eq_preset" => {
            crate::commands::audio::delete_eq_preset(app.clone(), s(&args, "id", "id"))?;
            Ok(json!(null))
        }
        "cache_track_eq" => {
            let bands: Vec<f32> = args
                .get("bands")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_f64())
                        .map(|f| f as f32)
                        .collect()
                })
                .unwrap_or_default();
            crate::commands::audio::cache_track_eq(
                app.clone(),
                s(&args, "trackId", "track_id"),
                bands,
            )?;
            Ok(json!(null))
        }

        // ── agent sessions & settings ────────────────────────────────
        "get_chat_session" => to_value(crate::agent::get_chat_session(
            app.clone(),
            s(&args, "sessionId", "session_id"),
            args.get("_paired_device_id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(String::from)
                .or_else(|| opt_s(&args, "deviceId", "device_id")),
            opt_s(&args, "_caller_permission", "_caller_permission"),
        )?),
        "list_chat_sessions" => to_value(crate::agent::list_chat_sessions(
            app.clone(),
            args.get("limit").and_then(|v| v.as_u64()).map(|v| v as u32),
            args.get("_paired_device_id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(String::from)
                .or_else(|| opt_s(&args, "deviceId", "device_id")),
            opt_s(&args, "_caller_permission", "_caller_permission"),
        )?),
        "delete_chat_session" => {
            crate::agent::delete_chat_session(
                app.clone(),
                s(&args, "sessionId", "session_id"),
                args.get("_paired_device_id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .or_else(|| opt_s(&args, "deviceId", "device_id")),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            )?;
            Ok(json!(null))
        }
        "get_session_trajectory" => to_value(crate::agent::get_session_trajectory(
            app.clone(),
            s(&args, "sessionId", "session_id"),
            args.get("limit")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize),
            args.get("_paired_device_id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(String::from)
                .or_else(|| opt_s(&args, "deviceId", "device_id")),
            opt_s(&args, "_caller_permission", "_caller_permission"),
        )?),
        "undo_last_agent_action" => {
            let msg = crate::agent::undo_last_agent_action(app.clone())?;
            Ok(json!({ "message": msg }))
        }
        "get_agent_settings" => to_value(crate::app_settings::get_agent_settings(app.clone())),
        "set_agent_settings" => to_value(crate::app_settings::set_agent_settings(
            app.clone(),
            opt_s(&args, "agentModel", "agent_model"),
            opt_s(&args, "apiBaseUrl", "api_base_url"),
        )?),

        // ── cross-device playback & auth ─────────────────────────────
        "publish_playback_state" => {
            let st = app
                .try_state::<crate::playback_sync::PlaybackSyncState>()
                .ok_or_else(|| "Playback sync not ready".to_string())?;
            let snapshot: crate::playback_sync::PlaybackSnapshot =
                serde_json::from_value(args.get("snapshot").cloned().unwrap_or(Value::Null))
                    .map_err(|e| format!("invalid snapshot: {}", e))?;
            crate::playback_sync::publish_playback_state(app.clone(), st, snapshot)?;
            Ok(json!(null))
        }
        "get_playback_state" => {
            let st = app
                .try_state::<crate::playback_sync::PlaybackSyncState>()
                .ok_or_else(|| "Playback sync not ready".to_string())?;
            to_value(crate::playback_sync::get_playback_state(st)?)
        }
        "send_remote_command" => {
            let st = app
                .try_state::<crate::playback_sync::PlaybackSyncState>()
                .ok_or_else(|| "Playback sync not ready".to_string())?;
            crate::playback_sync::send_remote_command(
                app.clone(),
                st,
                s(&args, "command", "command"),
                opt_s(&args, "fromDeviceId", "from_device_id"),
                opt_s(&args, "targetDeviceId", "target_device_id"),
                args.get("value").and_then(|v| v.as_f64()),
                args.get("payload").cloned().filter(|v| !v.is_null()),
            )?;
            Ok(json!(null))
        }
        "revoke_paired_device_cmd" => {
            crate::pairing::revoke_paired_device_cmd(app.clone(), s(&args, "id", "id"))?;
            Ok(json!(null))
        }
        "get_auth_info" => Ok(crate::server::get_auth_info(Some(args))),
        "get_room_share_info" => {
            let handle = app
                .try_state::<crate::server::ServerHandle>()
                .ok_or_else(|| "Server not ready".to_string())?;
            Ok(crate::server::get_room_share_info(app.clone(), handle))
        }
        "room_list" => {
            let st = room_st()?;
            to_value(crate::room::room_list(st, opt_s(&args, "deviceId", "device_id"))?)
        }
        "room_get" => {
            let st = room_st()?;
            to_value(crate::room::room_get(st, s(&args, "roomId", "room_id"))?)
        }

        other => Err(format!("command '{}' has no HTTP adapter", other)),
    }
}

/// Run one command. `Ok(Value)` mirrors a Tauri `Ok(T)`; `Err(String)` mirrors
/// `Err(String)` and is surfaced to the client as `{ "error": ... }`.
pub async fn dispatch(app: &AppHandle, cmd: &str, args: Value) -> Result<Value, String> {
    let db = || db_state(app);
    let room_st = || room_state(app);

    match cmd {
        // ── native / async work performed on the browser's behalf ───
        "global_search" => {
            let st = db()?;
            let yt_limit = args
                .get("ytLimit")
                .or_else(|| args.get("yt_limit"))
                .and_then(|v| v.as_u64())
                .map(|n| n as u32);
            let persist_youtube = args.get("_is_guest_token").and_then(|v| v.as_bool()) != Some(true)
                && args
                    .get("_caller_permission")
                    .and_then(|v| v.as_str())
                    .map(|p| p == "write" || p == "playback")
                    .unwrap_or(false);
            to_value(
                db::global_search_with_persist(
                    st,
                    s(&args, "query", "query"),
                    s(&args, "source", "source"),
                    yt_limit,
                    persist_youtube,
                )
                .await?,
            )
        }

        // ── native work performed on the browser's behalf ────────────
        "search_youtube" => {
            let limit = args.get("limit").and_then(|v| v.as_u64()).map(|v| v as u32);
            let query = s(&args, "query", "query");
            // `search_youtube` shells out to yt-dlp and waits for it. Running
            // that straight on an axum worker parks the worker for the whole
            // search, and the HTTP runtime only has four of them.
            let results = tokio::task::spawn_blocking(move || {
                crate::downloader::search_youtube(query, limit)
            })
            .await
            .map_err(|e| format!("search task failed: {}", e))??;
            to_value(results)
        }
        "youtube_mix" => {
            let limit = args.get("limit").and_then(|v| v.as_u64()).map(|v| v as u32);
            // `youtube_mix` does its own spawn_blocking, so no second one here.
            to_value(
                crate::streamer::youtube_mix(app.clone(), s(&args, "videoId", "video_id"), limit)
                    .await?,
            )
        }
        "insert_stream_track" => {
            let st = db()?;
            let track: crate::streamer::StreamTrack =
                serde_json::from_value(args.get("track").cloned().unwrap_or(Value::Null))
                    .map_err(|e| format!("invalid track payload: {}", e))?;
            to_value(crate::streamer::insert_stream_track(st, track).await?)
        }
        "fetch_lyrics" => to_value(
            crate::lyrics::fetch_lyrics(
                app.clone(),
                s(&args, "title", "title"),
                s(&args, "artist", "artist"),
                args.get("duration").and_then(|v| v.as_f64()),
                opt_s(&args, "trackId", "track_id"),
                opt_s(&args, "filePath", "file_path"),
            )
            .await?,
        ),
        "save_track_lyrics" => {
            crate::lyrics::save_track_lyrics(
                app.clone(),
                s(&args, "trackId", "track_id"),
                opt_s(&args, "title", "title"),
                opt_s(&args, "artist", "artist"),
                s(&args, "lrcContent", "lrc_content"),
                opt_s(&args, "source", "source"),
            )
            .await?;
            Ok(serde_json::json!(null))
        }
        "download_youtube" => {
            let watcher = app
                .try_state::<crate::WatcherState>()
                .ok_or_else(|| "Watcher not ready".to_string())?;
            let cfg = app
                .try_state::<crate::DbConfig>()
                .ok_or_else(|| "Config not ready".to_string())?;
            to_value(
                crate::downloader::download_youtube(
                    app.clone(),
                    watcher,
                    cfg,
                    s(&args, "url", "url"),
                    s(&args, "agentModel", "agent_model"),
                    String::new(), // key resolved from the OS keychain
                    opt_s(&args, "apiBaseUrl", "api_base_url"),
                    args.get("isPlaylist")
                        .or_else(|| args.get("is_playlist"))
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false),
                    args.get("playlistLimit")
                        .or_else(|| args.get("playlist_limit"))
                        .and_then(|v| v.as_u64())
                        .map(|v| v as u32),
                    opt_s(&args, "targetPlaylist", "target_playlist"),
                    opt_s(&args, "audioQuality", "audio_quality"),
                    args.get("autoFixMetadata")
                        .or_else(|| args.get("auto_fix_metadata"))
                        .and_then(|v| v.as_bool()),
                )
                .await?,
            )
        }
        "agent_chat" => {
            let prompt = {
                let p = s(&args, "prompt", "prompt");
                if p.is_empty() {
                    s(&args, "message", "message")
                } else {
                    p
                }
            };
            let caller_permission = opt_s(&args, "_caller_permission", "_caller_permission")
                .unwrap_or_else(|| "write".to_string());
            let caller_device_id = args
                .get("_paired_device_id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(String::from)
                .or_else(|| opt_s(&args, "deviceId", "device_id"));
            to_value(
                crate::agent::agent_chat_with_permission(
                    app.clone(),
                    s(&args, "sessionId", "session_id"),
                    prompt,
                    opt_s(&args, "contextJson", "context_json"),
                    s(&args, "agentModel", "agent_model"),
                    s(&args, "apiBaseUrl", "api_base_url"),
                    String::new(), // key resolved from the OS keychain
                    caller_device_id,
                    &caller_permission,
                )
                .await?,
            )
        }
        "save_agent_message" => {
            crate::agent::save_agent_message(
                app.clone(),
                s(&args, "sessionId", "session_id"),
                s(&args, "content", "content"),
                args.get("_paired_device_id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .or_else(|| opt_s(&args, "deviceId", "device_id")),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            )
            .await?;
            Ok(json!(null))
        }
        "analyze_track" => to_value(
            crate::commands::ai::analyze_track(
                app.clone(),
                s(&args, "title", "title"),
                s(&args, "artist", "artist"),
                s(&args, "model", "model"),
                String::new(),
                s(&args, "apiBaseUrl", "api_base_url"),
                opt_s(&args, "trackId", "track_id"),
                opt_s(&args, "filePath", "file_path"),
                opt_s(&args, "videoId", "video_id"),
            )
            .await?,
        ),
        "analyze_eq" => to_value(
            crate::commands::ai::analyze_eq(
                app.clone(),
                s(&args, "title", "title"),
                s(&args, "artist", "artist"),
                s(&args, "album", "album"),
                s(&args, "genre", "genre"),
                s(&args, "model", "model"),
                String::new(),
                s(&args, "apiBaseUrl", "api_base_url"),
                opt_s(&args, "trackId", "track_id"),
            )
            .await?,
        ),

        "audio_stop" => {
            crate::commands::audio::audio_stop(
                app.state(),
                app.state(),
                opt_s(&args, "channel", "channel"),
            )
            .await
            .map(|_| serde_json::Value::Null)
        }

        // ── Room feature commands (Wave R & V2) ──────────────────────
        "room_create" => {
            let st = room_st()?;
            let res = crate::room::room_create(
                app.clone(),
                st,
                s(&args, "name", "name"),
                opt_s(&args, "description", "description"),
                opt_s(&args, "visibility", "visibility"),
                opt_s(&args, "password", "password"),
                args.get("maxMembers").or_else(|| args.get("max_members")).and_then(|v| v.as_i64()).map(|n| n as i32),
                opt_s(&args, "playbackMode", "playback_mode"),
                opt_s(&args, "ownerDeviceId", "owner_device_id"),
                opt_s(&args, "ownerName", "owner_name"),
                opt_s(&args, "coverUrl", "cover_url"),
                args.get("isPinned").or_else(|| args.get("is_pinned")).and_then(|v| v.as_bool()),
                opt_s(&args, "repeatMode", "repeat_mode"),
                args.get("syncVolume").or_else(|| args.get("sync_volume")).and_then(|v| v.as_bool()),
                opt_s(&args, "requestPolicy", "request_policy"),
                opt_s(&args, "linkedPlaylistId", "linked_playlist_id"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }
        "room_update" => {
            let st = room_st()?;
            let res = crate::room::room_update(
                app.clone(),
                st,
                s(&args, "roomId", "room_id"),
                opt_s(&args, "name", "name"),
                opt_s(&args, "description", "description"),
                opt_s(&args, "visibility", "visibility"),
                opt_s(&args, "password", "password"),
                args.get("maxMembers").or_else(|| args.get("max_members")).and_then(|v| v.as_i64()).map(|n| n as i32),
                opt_s(&args, "playbackMode", "playback_mode"),
                opt_s(&args, "coverUrl", "cover_url"),
                opt_s(&args, "deviceId", "device_id"),
                opt_s(&args, "memberToken", "member_token"),
                args.get("isPinned").or_else(|| args.get("is_pinned")).and_then(|v| v.as_bool()),
                opt_s(&args, "repeatMode", "repeat_mode"),
                args.get("syncVolume").or_else(|| args.get("sync_volume")).and_then(|v| v.as_bool()),
                opt_s(&args, "requestPolicy", "request_policy"),
                opt_s(&args, "linkedPlaylistId", "linked_playlist_id"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }
        "room_delete" => {
            let st = room_st()?;
            let res = crate::room::room_delete(
                app.clone(),
                st,
                s(&args, "roomId", "room_id"),
                opt_s(&args, "deviceId", "device_id"),
                opt_s(&args, "memberToken", "member_token"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
                opt_s(&args, "reason", "reason"),
                args.get("adminBypass")
                    .or_else(|| args.get("admin_bypass"))
                    .and_then(|v| v.as_bool()),
            ).await?;
            to_value(res)
        }
        "room_join" => {
            let st = room_st()?;
            let res = crate::room::room_join(
                app.clone(),
                st,
                s(&args, "roomId", "room_id"),
                opt_s(&args, "password", "password"),
                opt_s(&args, "deviceName", "device_name"),
                args.get("_paired_device_id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .or_else(|| opt_s(&args, "deviceId", "device_id")),
                args.get("_client_ip")
                    .and_then(|v| v.as_str())
                    .map(String::from),
                opt_s(&args, "creatorToken", "creator_token"),
                args.get("adminBypass")
                    .or_else(|| args.get("admin_bypass"))
                    .and_then(|v| v.as_bool()),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }
        "room_leave" => {
            let st = room_st()?;
            let res = crate::room::room_leave(
                app.clone(),
                st,
                s(&args, "roomId", "room_id"),
                opt_s(&args, "deviceId", "device_id"),
                opt_s(&args, "memberToken", "member_token"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }
        "room_kick" => {
            let st = room_st()?;
            let res = crate::room::room_kick(
                app.clone(),
                st,
                s(&args, "roomId", "room_id"),
                s(&args, "targetDeviceId", "target_device_id"),
                opt_s(&args, "deviceId", "device_id"),
                opt_s(&args, "memberToken", "member_token"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }
        "room_set_role" => {
            let st = room_st()?;
            let res = crate::room::room_set_role(
                app.clone(),
                st,
                s(&args, "roomId", "room_id"),
                s(&args, "targetDeviceId", "target_device_id"),
                s(&args, "role", "role"),
                opt_s(&args, "deviceId", "device_id"),
                opt_s(&args, "memberToken", "member_token"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }
        "room_play" => {
            let st = room_st()?;
            let res = crate::room::room_play(
                app.clone(),
                st,
                s(&args, "roomId", "room_id"),
                opt_s(&args, "deviceId", "device_id"),
                opt_s(&args, "memberToken", "member_token"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }
        "room_playback_ready" => {
            let st = room_st()?;
            let res = crate::room::room_playback_ready(
                app.clone(),
                st,
                s(&args, "roomId", "room_id"),
                opt_s(&args, "trackId", "track_id"),
                opt_s(&args, "deviceId", "device_id"),
                opt_s(&args, "memberToken", "member_token"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }
        "room_pause" => {
            let st = room_st()?;
            let res = crate::room::room_pause(
                app.clone(),
                st,
                s(&args, "roomId", "room_id"),
                opt_s(&args, "deviceId", "device_id"),
                opt_s(&args, "memberToken", "member_token"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }
        "room_skip" => {
            let st = room_st()?;
            let res = crate::room::room_skip(
                app.clone(),
                st,
                s(&args, "roomId", "room_id"),
                opt_s(&args, "deviceId", "device_id"),
                opt_s(&args, "memberToken", "member_token"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }
        "room_previous" => {
            let st = room_st()?;
            let res = crate::room::room_previous(
                app.clone(),
                st,
                s(&args, "roomId", "room_id"),
                opt_s(&args, "deviceId", "device_id"),
                opt_s(&args, "memberToken", "member_token"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }
        "room_seek" => {
            let st = room_st()?;
            let seconds = args.get("seconds").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let res = crate::room::room_seek(
                app.clone(),
                st,
                s(&args, "roomId", "room_id"),
                seconds,
                opt_s(&args, "deviceId", "device_id"),
                opt_s(&args, "memberToken", "member_token"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }
        "room_set_volume" => {
            let st = room_st()?;
            let value = args.get("value").and_then(|v| v.as_f64()).unwrap_or(80.0);
            let res = crate::room::room_set_volume(
                app.clone(),
                st,
                s(&args, "roomId", "room_id"),
                value,
                opt_s(&args, "deviceId", "device_id"),
                opt_s(&args, "memberToken", "member_token"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }
        "room_queue_add" => {
            let st = room_st()?;
            let res = crate::room::room_queue_add(
                app.clone(),
                st,
                s(&args, "roomId", "room_id"),
                s(&args, "trackId", "track_id"),
                opt_s(&args, "deviceId", "device_id"),
                opt_s(&args, "memberToken", "member_token"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }
        "room_queue_remove" => {
            let st = room_st()?;
            let pos = args.get("position").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let res = crate::room::room_queue_remove(
                app.clone(),
                st,
                s(&args, "roomId", "room_id"),
                pos,
                opt_s(&args, "deviceId", "device_id"),
                opt_s(&args, "memberToken", "member_token"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }
        "room_queue_reorder" => {
            let st = room_st()?;
            let from = args.get("from").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let to = args.get("to").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let res = crate::room::room_queue_reorder(
                app.clone(),
                st,
                s(&args, "roomId", "room_id"),
                from,
                to,
                opt_s(&args, "deviceId", "device_id"),
                opt_s(&args, "memberToken", "member_token"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }
        "room_queue_clear" => {
            let st = room_st()?;
            let res = crate::room::room_queue_clear(
                app.clone(),
                st,
                s(&args, "roomId", "room_id"),
                opt_s(&args, "deviceId", "device_id"),
                opt_s(&args, "memberToken", "member_token"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }
        "room_queue_add_playlist" => {
            let st = room_st()?;
            let res = crate::room::room_queue_add_playlist(
                app.clone(),
                st,
                s(&args, "roomId", "room_id"),
                s(&args, "playlistId", "playlist_id"),
                opt_s(&args, "deviceId", "device_id"),
                opt_s(&args, "memberToken", "member_token"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }
        "room_set_repeat" => {
            let st = room_st()?;
            let res = crate::room::room_set_repeat(
                app.clone(),
                st,
                s(&args, "roomId", "room_id"),
                s(&args, "repeatMode", "repeat_mode"),
                opt_s(&args, "deviceId", "device_id"),
                opt_s(&args, "memberToken", "member_token"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }
        "room_queue_add_batch" => {
            let st = room_st()?;
            let track_ids: Vec<String> = args
                .get("trackIds")
                .or_else(|| args.get("track_ids"))
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let res = crate::room::room_queue_add_batch(
                app.clone(),
                st,
                s(&args, "roomId", "room_id"),
                track_ids,
                opt_s(&args, "deviceId", "device_id"),
                opt_s(&args, "memberToken", "member_token"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }
        "room_save_as_playlist" => {
            let st = room_st()?;
            let res = crate::room::room_save_as_playlist(
                app.clone(),
                st,
                s(&args, "roomId", "room_id"),
                s(&args, "playlistName", "playlist_name"),
                opt_s(&args, "deviceId", "device_id"),
                opt_s(&args, "memberToken", "member_token"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }
        "room_heartbeat" => {
            let st = room_st()?;
            let res = crate::room::room_heartbeat(
                st,
                s(&args, "roomId", "room_id"),
                opt_s(&args, "deviceId", "device_id"),
                opt_s(&args, "memberToken", "member_token"),
                opt_s(&args, "agentSessionId", "agent_session_id"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }
        "room_transfer_ownership" => {
            let st = room_st()?;
            let res = crate::room::room_transfer_ownership(
                app.clone(),
                st,
                s(&args, "roomId", "room_id"),
                s(&args, "targetDeviceId", "target_device_id"),
                opt_s(&args, "deviceId", "device_id"),
                opt_s(&args, "memberToken", "member_token"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }
        "room_request_add" => {
            let st = room_st()?;
            let res = crate::room::room_request_add(
                app.clone(),
                st,
                s(&args, "roomId", "room_id"),
                s(&args, "trackId", "track_id"),
                opt_s(&args, "note", "note"),
                opt_s(&args, "deviceId", "device_id"),
                opt_s(&args, "memberToken", "member_token"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }
        "room_request_list" => {
            let st = room_st()?;
            let res = crate::room::room_request_list(
                st,
                s(&args, "roomId", "room_id"),
            )?;
            to_value(res)
        }
        "room_request_vote" => {
            let st = room_st()?;
            let res = crate::room::room_request_vote(
                app.clone(),
                st,
                s(&args, "roomId", "room_id"),
                s(&args, "requestId", "request_id"),
                opt_s(&args, "deviceId", "device_id"),
                opt_s(&args, "memberToken", "member_token"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }
        "room_request_approve" => {
            let st = room_st()?;
            let res = crate::room::room_request_approve(
                app.clone(),
                st,
                s(&args, "roomId", "room_id"),
                s(&args, "requestId", "request_id"),
                opt_s(&args, "mode", "mode"),
                opt_s(&args, "saveToPlaylistId", "save_to_playlist_id"),
                opt_s(&args, "deviceId", "device_id"),
                opt_s(&args, "memberToken", "member_token"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }
        "room_request_reject" => {
            let st = room_st()?;
            let res = crate::room::room_request_reject(
                app.clone(),
                st,
                s(&args, "roomId", "room_id"),
                s(&args, "requestId", "request_id"),
                opt_s(&args, "deviceId", "device_id"),
                opt_s(&args, "memberToken", "member_token"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }
        "room_request_remove" => {
            let st = room_st()?;
            let res = crate::room::room_request_remove(
                app.clone(),
                st,
                s(&args, "roomId", "room_id"),
                s(&args, "requestId", "request_id"),
                opt_s(&args, "deviceId", "device_id"),
                opt_s(&args, "memberToken", "member_token"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }
        "room_report" => {
            let st = room_st()?;
            let res = crate::room::room_report(
                app.clone(),
                st,
                s(&args, "roomId", "room_id"),
                s(&args, "reason", "reason"),
                args.get("_paired_device_id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .or_else(|| opt_s(&args, "deviceId", "device_id")),
                opt_s(&args, "reporterName", "reporter_name")
                    .or_else(|| opt_s(&args, "deviceName", "device_name")),
                opt_s(&args, "memberToken", "member_token"),
                opt_s(&args, "_caller_permission", "_caller_permission"),
            ).await?;
            to_value(res)
        }

        other => {
            let app_owned = app.clone();
            let cmd_owned = other.to_string();
            tokio::task::spawn_blocking(move || dispatch_sync(&app_owned, &cmd_owned, args))
                .await
                .map_err(|e| format!("command '{}' task failed: {}", other, e))?
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_arg_accepts_camel_and_snake_case() {
        let camel = json!({ "playlistId": "p1" });
        let snake = json!({ "playlist_id": "p1" });
        assert_eq!(s(&camel, "playlistId", "playlist_id"), "p1");
        assert_eq!(s(&snake, "playlistId", "playlist_id"), "p1");
    }

    #[test]
    fn test_missing_arg_is_empty_not_panic() {
        assert_eq!(s(&json!({}), "a", "b"), "");
        assert_eq!(opt_s(&json!({}), "a", "b"), None);
        assert_eq!(u32_arg(&json!({}), "a", "b"), 0);
    }

    #[test]
    fn test_every_exposed_command_has_an_adapter() {
        // A command in the allowlist without an adapter would 400 at runtime.
        // The dispatcher's fallback arm is the only place that says so, and it
        // is unreachable for names listed here.
        let src = include_str!("server_dispatch.rs");
        for cmd in crate::server::EXPOSED_COMMANDS {
            assert!(
                src.contains(&format!("\"{}\" =>", cmd)),
                "EXPOSED_COMMANDS lists '{}' but server_dispatch has no arm for it",
                cmd
            );
        }
    }
}
