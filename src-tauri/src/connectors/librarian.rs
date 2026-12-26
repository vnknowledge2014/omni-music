//! `librarian` GAP Connector (`TrustTier::T0`, 15 operations).
//!
//! Covers AI Librarian chat & sessions (`owner_device_id` isolated), reasoning/trajectory log,
//! track/EQ AI analysis, download follow-up (`host:desktop`), and long-term memories synced to
//! both SQLite `agent_memory` and `SqliteContextStore` (`ScopeSpec::Private` / `ScopeSpec::Global`
//! with `SUPERSEDES` edges), plus `@join library_Track.memories` batching via `foreach`.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use gap_ngc_sdk::connector::{BoxStream, CallScope, Connector, NgcResult};
use gap_proto::ngc::v1::{
    DescribeRequest, DescribeResponse, MutateRequest, MutateResponse, OpKind as ProtoOpKind,
    Protocol, QueryRequest, QueryResponse, SideEffectHint,
};
use gap_store::types::{
    Caller as StoreCaller, Direction, EdgeId, EdgeResolution, EdgeType, NewEdge, NewNode, NodeId,
    NodeType, Provenance, ScopeSpec, TraverseQuery, TraverseStrategy,
};
use gap_store::ContextStore;
use serde_json::{Map as JsonMap, Value, json};
use tauri::Manager;

use crate::connectors::{
    CallerMeta, OmniRuntimeHandles, arg_i64, arg_str, arg_string_vec, arg_u32, arg_usize,
    caller_meta_and_sanitize, describe_ok, ex, mutate_dry_run_ok, mutate_ok, ngc_forbidden,
    ngc_from_domain_err, ngc_invalid, ok_foreach_stream, ok_object_stream, ok_single_object_stream,
    op_desc, prost_struct_to_map, req_str, strip_branch, with_op_annotations,
};
use crate::gap_gateway::omni_tenant_id;

const SDL: &str = r#"
type ChatMessageRec {
    id: ID!
    session_id: ID!
    role: String!
    content: String!
    created_at: Int!
    metadata_json: String
}

type ChatSession {
    id: ID!
    title: String
    updated_at: Int!
}

type TrajectoryEventRec {
    id: Int!
    session_id: ID!
    turn_id: String!
    seq: Int!
    event_type: String!
    payload_json: String!
    created_at: Int!
}

type AgentMemory {
    id: ID!
    type: String!
    content: String!
    created_at: Int!
    trackId: ID
    scope: String
    contextNodeId: ID
}

type TrackSystemOneProfile {
    mood: String!
    mood_confidence: Float!
    focus_fit: Float!
    workout_energy: Float!
    relax_calmness: Float!
    is_instrumental_prob: Float!
    backend: String!
}

type TrackAnalysisPayload {
    suggestion: String
    vibe: String
    sentiment: String
    bpm: Int
    system_one: TrackSystemOneProfile
}

type TrackAnalysisResult {
    analysis: TrackAnalysisPayload!
}

type EqAnalysisResult {
    bands: [Float!]!
    reason: String
    system_one_confidence: Float
    backend: String
}

type AgentChatResult {
    reply: String!
    sessionId: ID!
    ownerDeviceId: ID!
    targetDeviceId: ID
}

type DeleteChatSessionResult {
    ok: Boolean!
    sessionId: ID!
}

type UndoActionResult {
    message: String!
}

type SaveAgentMessageResult {
    ok: Boolean!
    sessionId: ID!
}

type ProcessDownloadFollowupResult {
    ok: Boolean!
    message: String
}

type AgentMemoryResult {
    ok: Boolean!
    id: ID!
    contextNodeId: ID
}

type DeleteAgentMemoryResult {
    ok: Boolean!
    id: ID!
}

type LibrarianAck {
    ok: Boolean!
}

type LearnReasoningResult {
    ok: Boolean!
    id: ID!
    contextNodeId: ID
    text: String!
}

type Query {
    getChatSession(sessionId: ID, session_id: ID, deviceId: ID, device_id: ID): [ChatMessageRec!]!
    listChatSessions(limit: Int, deviceId: ID, device_id: ID): [ChatSession!]!
    getSessionTrajectory(
        sessionId: ID,
        session_id: ID,
        limit: Int,
        deviceId: ID,
        device_id: ID
    ): [TrajectoryEventRec!]!
    getAgentMemories(query: String, trackId: ID, track_id: ID, limit: Int): [AgentMemory!]!
    analyzeTrack(
        title: String!,
        artist: String!,
        model: String,
        apiKey: String,
        api_key: String,
        apiBaseUrl: String,
        api_base_url: String,
        trackId: ID,
        track_id: ID,
        filePath: String,
        file_path: String,
        videoId: ID,
        video_id: ID
    ): TrackAnalysisResult!
    analyzeEq(
        title: String!,
        artist: String!,
        album: String,
        genre: String,
        model: String,
        apiKey: String,
        api_key: String,
        apiBaseUrl: String,
        api_base_url: String,
        trackId: ID,
        track_id: ID,
        autoApply: Boolean,
        auto_apply: Boolean
    ): EqAnalysisResult!
}

type Mutation {
    agentChat(
        sessionId: ID,
        session_id: ID,
        prompt: String,
        message: String,
        contextJson: String,
        context_json: String,
        agentModel: String,
        agent_model: String,
        apiBaseUrl: String,
        api_base_url: String,
        apiKey: String,
        api_key: String,
        deviceId: ID,
        device_id: ID,
        targetDeviceId: ID,
        target_device_id: ID,
        roomMemberToken: String,
        room_member_token: String
    ): AgentChatResult!

    deleteChatSession(sessionId: ID, session_id: ID, deviceId: ID, device_id: ID): DeleteChatSessionResult!

    undoLastAgentAction(entryId: Int, entry_id: Int): UndoActionResult!

    saveAgentMessage(
        sessionId: ID,
        session_id: ID,
        content: String!,
        deviceId: ID,
        device_id: ID
    ): SaveAgentMessageResult!

    processDownloadFollowup(
        sessionId: ID,
        session_id: ID,
        successTracks: [String!],
        success_tracks: [String!],
        targetPlaylist: String,
        target_playlist: String,
        url: String!,
        deviceId: ID,
        device_id: ID
    ): ProcessDownloadFollowupResult!

    addAgentMemory(
        memoryType: String,
        memory_type: String,
        type: String,
        content: String!,
        scope: String,
        trackId: ID,
        track_id: ID,
        supersedesId: ID,
        supersedes_id: ID
    ): AgentMemoryResult!

    deleteAgentMemory(id: ID, compensationToken: String): DeleteAgentMemoryResult!

    clearAgentMemories: LibrarianAck!

    learnReasoning(
        problem: String!,
        solution: String!,
        scope: String,
        supersedesId: ID,
        supersedes_id: ID
    ): LearnReasoningResult!
}
"#;

pub fn compensation_map() -> std::collections::BTreeMap<String, String> {
    let mut map = std::collections::BTreeMap::new();
    map.insert(
        "addAgentMemory".to_owned(),
        "librarian.deleteAgentMemory".to_owned(),
    );
    map
}

struct MemorySyncArgs<'a> {
    meta: &'a CallerMeta,
    mem_id: &'a str,
    memory_type: &'a str,
    content: &'a str,
    scope_arg: Option<&'a str>,
    track_id: Option<&'a str>,
    supersedes_raw: Option<&'a str>,
}

pub struct LibrarianConnector {
    handles: Arc<OmniRuntimeHandles>,
    node_index: Arc<RwLock<HashMap<String, NodeId>>>,
}

impl LibrarianConnector {
    #[must_use]
    pub fn new(handles: Arc<OmniRuntimeHandles>) -> Self {
        Self {
            handles,
            node_index: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    fn require_desktop(meta: &CallerMeta, op: &str) -> Result<(), gap_core::error::NgcErrorInfo> {
        if meta.is_desktop_ipc {
            Ok(())
        } else {
            Err(ngc_forbidden(format!(
                "`librarian.{op}` is restricted to host:desktop callers"
            )))
        }
    }

    fn resolve_device_id(
        args: &serde_json::Map<String, Value>,
        meta: &CallerMeta,
    ) -> Option<String> {
        if meta.is_desktop_ipc {
            arg_str(args, &["deviceId", "device_id"])
        } else if let Some(ref dev) = meta.paired_device_id {
            Some(dev.clone())
        } else {
            arg_str(args, &["deviceId", "device_id"])
        }
    }

    fn store_caller_for_meta(meta: &CallerMeta) -> StoreCaller {
        let principal = if meta.is_desktop_ipc {
            "desktop".to_owned()
        } else if meta.is_guest {
            "guest".to_owned()
        } else if let Some(ref dev) = meta.paired_device_id {
            format!("paired:{dev}")
        } else {
            "admin-web".to_owned()
        };
        StoreCaller::new(principal)
    }

    fn sync_memory_to_context_store(&self, input: MemorySyncArgs<'_>) -> Option<String> {
        let MemorySyncArgs {
            meta,
            mem_id,
            memory_type,
            content,
            scope_arg,
            track_id,
            supersedes_raw,
        } = input;
        let store = self.handles.context_store()?;
        let tenant = gap_core::ids::TenantScope::new(omni_tenant_id());
        let writer = Self::store_caller_for_meta(meta);

        let use_private = match scope_arg.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            Some("private") => true,
            Some("global") => false,
            _ => !meta.is_desktop_ipc && meta.permission != "write",
        };
        let scope = if use_private {
            ScopeSpec::Private
        } else {
            ScopeSpec::Global
        };

        let mut props = JsonMap::new();
        props.insert("memoryId".to_owned(), Value::String(mem_id.to_owned()));
        props.insert("memoryType".to_owned(), Value::String(memory_type.to_owned()));
        props.insert("content".to_owned(), Value::String(content.to_owned()));
        if let Some(tid) = track_id.filter(|s| !s.trim().is_empty()) {
            props.insert("trackId".to_owned(), Value::String(tid.to_owned()));
        }

        let explicit_id = if matches!(scope, ScopeSpec::Global) {
            NodeId::new(format!("mem_{mem_id}")).ok()
        } else {
            None
        };

        let label: String = content.chars().take(120).collect();
        let node = NewNode {
            id: explicit_id,
            node_type: NodeType::new("AgentMemory").ok()?,
            label: if label.is_empty() {
                memory_type.to_owned()
            } else {
                label
            },
            summary: Some(content.chars().take(512).collect()),
            props,
            scope,
            provenance: Provenance::new(format!("omni-librarian:{}", writer.principal)),
        };

        let node_id = store.put_node(&tenant, &writer, node).ok()?;
        if let Ok(mut idx) = self.node_index.write() {
            idx.insert(mem_id.to_owned(), node_id.clone());
        }

        if let (Ok(mem_anchor_id), Ok(mem_anchor_type), Ok(in_mem_edge)) = (
            NodeId::new("omni_agent_memories_anchor"),
            NodeType::new("MemoryAnchor"),
            EdgeType::new("IN_MEMORY_INDEX"),
        ) {
            let ensure_anchor = store
                .get_node(&tenant, &writer, &mem_anchor_id, None)
                .ok()
                .flatten()
                .is_some()
                || store
                    .put_node(
                        &tenant,
                        &writer,
                        NewNode {
                            id: Some(mem_anchor_id.clone()),
                            node_type: mem_anchor_type,
                            label: "omni_agent_memories".to_owned(),
                            summary: None,
                            props: JsonMap::new(),
                            scope: ScopeSpec::Global,
                            provenance: Provenance::new("omni-librarian:memory-index"),
                        },
                    )
                    .is_ok();
            if ensure_anchor {
                if let Ok(edge_id) = EdgeId::new(format!("mem_idx:{node_id}")) {
                    let edge = NewEdge {
                        id: Some(edge_id),
                        edge_type: in_mem_edge,
                        from: node_id.clone(),
                        to: mem_anchor_id,
                        props: JsonMap::new(),
                        confidence: Some(1.0),
                        resolution: EdgeResolution::Exact,
                        provenance: Provenance::new("omni-librarian:memory-index"),
                    };
                    let _ = store.put_edge(&tenant, &writer, edge);
                }
            }
        }

        if let Some(tid) = track_id.filter(|s| !s.trim().is_empty()) {
            if let (Ok(anchor_id), Ok(anchor_type), Ok(about_edge)) = (
                NodeId::new(format!("track:{tid}")),
                NodeType::new("TrackAnchor"),
                EdgeType::new("ABOUT_TRACK"),
            ) {
                let mut anchor_props = JsonMap::new();
                anchor_props.insert("trackId".to_owned(), Value::String(tid.to_owned()));
                let anchor_node = NewNode {
                    id: Some(anchor_id.clone()),
                    node_type: anchor_type,
                    label: tid.to_owned(),
                    summary: None,
                    props: anchor_props,
                    scope: ScopeSpec::Global,
                    provenance: Provenance::new("omni-librarian:track-anchor"),
                };
                if store.put_node(&tenant, &writer, anchor_node).is_ok() {
                    if let Ok(edge_id) = EdgeId::new(format!("about_track:{node_id}:{anchor_id}")) {
                        let edge = NewEdge {
                            id: Some(edge_id),
                            edge_type: about_edge,
                            from: node_id.clone(),
                            to: anchor_id,
                            props: JsonMap::new(),
                            confidence: Some(1.0),
                            resolution: EdgeResolution::Exact,
                            provenance: Provenance::new("omni-librarian:track-anchor"),
                        };
                        let _ = store.put_edge(&tenant, &writer, edge);
                    }
                }
            }
        }

        if let Some(sup_raw) = supersedes_raw.filter(|s| !s.trim().is_empty()) {
            let old_node_id = self
                .node_index
                .read()
                .ok()
                .and_then(|idx| idx.get(sup_raw).cloned())
                .or_else(|| NodeId::new(format!("mem_{sup_raw}")).ok())
                .or_else(|| NodeId::new(sup_raw).ok());
            if let Some(old_id) = old_node_id {
                if let (Ok(edge_id), Ok(edge_type)) = (
                    EdgeId::new(format!("supersedes:{node_id}:{old_id}")),
                    EdgeType::new("SUPERSEDES"),
                ) {
                    let edge = NewEdge {
                        id: Some(edge_id),
                        edge_type,
                        from: node_id.clone(),
                        to: old_id,
                        props: JsonMap::new(),
                        confidence: Some(1.0),
                        resolution: EdgeResolution::Exact,
                        provenance: Provenance::new("omni-librarian:memory"),
                    };
                    let _ = store.put_edge(&tenant, &writer, edge);
                }
            }
        }

        Some(node_id.to_string())
    }

    fn collect_visible_context_memories(&self, meta: &CallerMeta) -> Vec<Value> {
        let Some(store) = self.handles.context_store() else {
            return Vec::new();
        };
        let tenant = gap_core::ids::TenantScope::new(omni_tenant_id());
        let caller = Self::store_caller_for_meta(meta);
        let (Ok(anchor_id), Ok(edge_ty)) = (
            NodeId::new("omni_agent_memories_anchor"),
            EdgeType::new("IN_MEMORY_INDEX"),
        ) else {
            return Vec::new();
        };
        let tq = TraverseQuery {
            from: anchor_id.clone(),
            edge_types: Some(vec![edge_ty]),
            direction: Direction::Inbound,
            max_depth: 1,
            strategy: TraverseStrategy::Bfs,
            as_of: None,
            scopes: None,
            first: 100,
            visited_cap: Some(200),
            after: None,
        };
        let Ok(trav) = store.traverse(&tenant, &caller, &tq) else {
            return Vec::new();
        };
        trav.nodes
            .into_iter()
            .filter(|n| n.id != anchor_id && n.node_type.as_str() == "AgentMemory")
            .map(|node| {
                let mem_id = node
                    .props
                    .get("memoryId")
                    .and_then(Value::as_str)
                    .unwrap_or(node.id.as_str())
                    .to_owned();
                let mem_type = node
                    .props
                    .get("memoryType")
                    .and_then(Value::as_str)
                    .unwrap_or("note")
                    .to_owned();
                let content = node
                    .props
                    .get("content")
                    .and_then(Value::as_str)
                    .unwrap_or(&node.label)
                    .to_owned();
                let track_val = node
                    .props
                    .get("trackId")
                    .cloned()
                    .unwrap_or(Value::Null);
                json!({
                    "id": mem_id,
                    "type": mem_type,
                    "content": content,
                    "created_at": node.valid_from.unix_micros() / 1_000_000,
                    "trackId": track_val,
                    "scope": node.scope.as_str(),
                    "contextNodeId": node.id.as_str()
                })
            })
            .collect()
    }

    fn tombstones_for_delete(&self, meta: &CallerMeta, mem_id: &str) -> bool {
        let Some(store) = self.handles.context_store() else {
            return false;
        };
        let tenant = gap_core::ids::TenantScope::new(omni_tenant_id());
        let writer = Self::store_caller_for_meta(meta);
        if let Some(node_id) = self
            .node_index
            .read()
            .ok()
            .and_then(|idx| idx.get(mem_id).cloned())
        {
            if store.tombstone_node(&tenant, &writer, &node_id).is_ok() {
                if let Ok(mut idx) = self.node_index.write() {
                    idx.remove(mem_id);
                }
                return true;
            }
            return false;
        }
        if let Ok(nid) = NodeId::new(format!("mem_{mem_id}")) {
            if store.tombstone_node(&tenant, &writer, &nid).is_ok() {
                return true;
            }
        }
        // Fallback after restart for Private nodes (UUIDv7 IDs): find visible node via anchor traversal.
        if let (Ok(anchor_id), Ok(edge_ty)) = (
            NodeId::new("omni_agent_memories_anchor"),
            EdgeType::new("IN_MEMORY_INDEX"),
        ) {
            let tq = TraverseQuery {
                from: anchor_id,
                edge_types: Some(vec![edge_ty]),
                direction: Direction::Inbound,
                max_depth: 1,
                strategy: TraverseStrategy::Bfs,
                as_of: None,
                scopes: None,
                first: 100,
                visited_cap: Some(200),
                after: None,
            };
            if let Ok(trav) = store.traverse(&tenant, &writer, &tq) {
                for node in trav.nodes {
                    if node.props.get("memoryId").and_then(Value::as_str) == Some(mem_id)
                        && store.tombstone_node(&tenant, &writer, &node.id).is_ok()
                    {
                        return true;
                    }
                }
            }
        }
        false
    }

    fn resolve_model_and_base(&self, model: &str, base_opt: Option<&str>) -> (String, String) {
        if let Some(ref app) = self.handles.app_handle {
            let m = crate::app_settings::resolve_model(app, model);
            let b = crate::app_settings::resolve_base_url(app, base_opt.unwrap_or(""));
            (m, b)
        } else {
            let dir = self.handles.app_data_dir();
            let m = crate::app_settings::resolve_model_in_dir(&dir, model);
            let b = crate::app_settings::resolve_base_url_in_dir(&dir, base_opt.unwrap_or(""));
            (m, b)
        }
    }
}

impl Connector for LibrarianConnector {
    async fn describe(
        &self,
        _request: DescribeRequest,
        _scope: CallScope,
    ) -> NgcResult<DescribeResponse> {
        let operations = vec![
            op_desc("getChatSession", ProtoOpKind::Query, SideEffectHint::SeNone, "Retrieve AI Librarian conversation history scoped by owner_device_id.", vec![
                ex("Get chat history for a session", "query { getChatSession(sessionId: \"s1\") { id role content } }"),
                ex("Lấy lịch sử trò chuyện với AI Librarian", "query { getChatSession(sessionId: \"s1\") { role content } }"),
                ex("获取AI音乐管家的会话记录", "query { getChatSession(sessionId: \"s1\") { role content } }"),
            ], "", false, vec!["id"]),
            op_desc("listChatSessions", ProtoOpKind::Query, SideEffectHint::SeNone, "List AI chat sessions belonging to caller owner_device_id.", vec![
                ex("List recent AI chat sessions", "query { listChatSessions(limit: 20) { id title updated_at } }"),
                ex("Liệt kê các cuộc hội thoại AI gần đây", "query { listChatSessions(limit: 20) { id title } }"),
                ex("列出最近的AI对话列表", "query { listChatSessions(limit: 20) { id title } }"),
            ], "", false, vec!["id"]),
            op_desc("getSessionTrajectory", ProtoOpKind::Query, SideEffectHint::SeNone, "Read reasoning trajectory events for a chat session.", vec![
                ex("Get tool execution trajectory for session", "query { getSessionTrajectory(sessionId: \"s1\") { seq event_type payload_json } }"),
                ex("Xem chuỗi suy luận và công cụ đã gọi trong phiên chat", "query { getSessionTrajectory(sessionId: \"s1\") { seq event_type } }"),
                ex("查看AI会话工具调用轨迹", "query { getSessionTrajectory(sessionId: \"s1\") { seq event_type } }"),
            ], "", false, vec!["id"]),
            op_desc("getAgentMemories", ProtoOpKind::Query, SideEffectHint::SeNone, "List or search long-term Agent memories (supports @join track.memories foreach).", vec![
                ex("List stored AI librarian memories", "query { getAgentMemories { id type content created_at } }"),
                ex("Xem bộ nhớ dài hạn của trợ lý AI", "query { getAgentMemories { id type content } }"),
                ex("查看AI长时记忆条目", "query { getAgentMemories { id type content } }"),
            ], "", false, vec!["id"]),
            op_desc("analyzeTrack", ProtoOpKind::Query, SideEffectHint::SeNone, "Analyze song meaning, themes, story, mood, instrumentation, and BPM via LLM/audio without fetching large synced lyrics payloads. Prefer this over media.fetchLyrics when asked about a song's meaning or vibe.", vec![
                ex("Analyze song meaning, themes, and mood", "query { analyzeTrack(title: \"Yellow\", artist: \"Coldplay\") { analysis { suggestion vibe sentiment bpm system_one { mood mood_confidence } } } }"),
                ex("Phân tích ý nghĩa, câu chuyện và cảm xúc bài hát", "query { analyzeTrack(title: \"Lạc Trôi\", artist: \"Sơn Tùng M-TP\") { analysis { suggestion vibe sentiment bpm } } }"),
                ex("深度解析歌曲含义、主题、情感与音乐背景（无需拉取完整同步歌词）", "query { analyzeTrack(title: \"Yellow\", artist: \"Coldplay\") { analysis { suggestion vibe sentiment bpm } } }"),
            ], "", false, vec![]),
            op_desc("analyzeEq", ProtoOpKind::Query, SideEffectHint::SeNone, "Compute optimal 10-band EQ curve tailored to a song's genre and production.", vec![
                ex("Analyze recommended EQ profile for a song", "query { analyzeEq(title: \"Time\", artist: \"Pink Floyd\", genre: \"Progressive Rock\") { bands reason system_one_confidence } }"),
                ex("Đề xuất cấu hình EQ phù hợp cho bài hát", "query { analyzeEq(title: \"Time\", artist: \"Pink Floyd\") { bands reason } }"),
                ex("为歌曲智能分析10段均衡器曲线", "query { analyzeEq(title: \"Time\", artist: \"Pink Floyd\") { bands reason } }"),
            ], "", false, vec![]),
            with_op_annotations(
                op_desc("agentChat", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Send prompt to the 5-meta-tool System-1/System-2 AI Music Librarian. `deviceId` identifies the isolated chat session owner (`\"desktop\"` is reserved/forbidden for non-desktop and federated peer callers under Guardrail C2 — omit `deviceId` when calling from a peer). Use optional `targetDeviceId` to select the playback/UI/room target device (e.g. `\"desktop\"`; defaults to `\"desktop\"` for write-scoped `peer:*` callers).", vec![
                    ex("Ask AI Music Librarian a question or task", "mutation { agentChat(sessionId: \"s1\", prompt: \"Recommend chill songs\") { reply sessionId ownerDeviceId targetDeviceId } }"),
                    ex("Delegate playback or UI control from a federated peer to Desktop (omit deviceId)", "mutation { agentChat(prompt: \"Play Backstreet Boys\", targetDeviceId: \"desktop\") { reply sessionId ownerDeviceId targetDeviceId } }"),
                    ex("Nhắn tin hoặc giao việc cho AI Music Librarian", "mutation { agentChat(sessionId: \"s1\", prompt: \"Tạo playlist nhạc Acoustic\") { reply sessionId ownerDeviceId targetDeviceId } }"),
                    ex("向AI音乐管家发送对话或指令", "mutation { agentChat(sessionId: \"s1\", prompt: \"推荐几首放松的歌\") { reply sessionId ownerDeviceId targetDeviceId } }"),
                ], "", true, vec!["sessionId"]),
                &[
                    (
                        "deviceId_semantics",
                        "Isolated chat session owner (`ownerDeviceId`). `\"desktop\"` is forbidden for non-desktop/peer callers (Guardrail C2); omit `deviceId` when calling from a federated peer.",
                    ),
                    (
                        "targetDeviceId_semantics",
                        "Playback/UI/room action target device (e.g. `\"desktop\"` or paired device ID). Defaults to `\"desktop\"` for write-scoped `peer:*` callers; non-write and guest callers cannot target `\"desktop\"` or `\"host\"`.",
                    ),
                ],
            ),
            op_desc("deleteChatSession", ProtoOpKind::Mutation, SideEffectHint::SeIrreversible, "Delete a chat session owned by caller device_id.", vec![
                ex("Delete an owned chat session", "mutation { deleteChatSession(sessionId: \"s1\") { ok sessionId } }"),
                ex("Xoá lịch sử phiên trò chuyện", "mutation { deleteChatSession(sessionId: \"s1\") { ok sessionId } }"),
                ex("删除归属当前设备的对话记录", "mutation { deleteChatSession(sessionId: \"s1\") { ok sessionId } }"),
            ], "", true, vec!["sessionId"]),
            op_desc("undoLastAgentAction", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Undo the last library or metadata action performed by the AI agent.", vec![
                ex("Undo last AI agent mutation", "mutation { undoLastAgentAction { message } }"),
                ex("Hoàn tác thao tác gần nhất của AI", "mutation { undoLastAgentAction { message } }"),
                ex("撤销上一次AI操作", "mutation { undoLastAgentAction { message } }"),
            ], "", true, vec![]),
            op_desc("saveAgentMessage", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Append an assistant message to an owned chat session.", vec![
                ex("Save agent follow-up message to session", "mutation { saveAgentMessage(sessionId: \"s1\", content: \"Done\") { ok sessionId } }"),
                ex("Lưu tin nhắn phản hồi vào phiên chat", "mutation { saveAgentMessage(sessionId: \"s1\", content: \"Xong\") { ok sessionId } }"),
                ex("将消息保存到会话历史", "mutation { saveAgentMessage(sessionId: \"s1\", content: \"完成\") { ok sessionId } }"),
            ], "", true, vec!["sessionId"]),
            op_desc("processDownloadFollowup", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Desktop-only add completed YouTube downloads to target playlist and post follow-up.", vec![
                ex("Process completed download follow-up for playlist", "mutation { processDownloadFollowup(sessionId: \"s1\", targetPlaylist: \"Favorites\", url: \"https://youtube.com/...\") { ok message } }"),
                ex("Xử lý hậu kỳ sau khi tải nhạc để thêm vào playlist", "mutation { processDownloadFollowup(sessionId: \"s1\", targetPlaylist: \"Mix\", url: \"https://youtube.com/...\") { ok message } }"),
                ex("下载完成后自动加入目标歌单并通知会话", "mutation { processDownloadFollowup(sessionId: \"s1\", targetPlaylist: \"Mix\", url: \"https://youtube.com/...\") { ok message } }"),
            ], "", true, vec!["sessionId"]),
            op_desc("addAgentMemory", ProtoOpKind::Mutation, SideEffectHint::SeReversible, "Store a durable long-term memory synced with SqliteContextStore (Private/Global + SUPERSEDES).", vec![
                ex("Save user music preference to memory", "mutation { addAgentMemory(memoryType: \"preference\", content: \"Likes city pop\", scope: \"private\") { ok id contextNodeId } }"),
                ex("Lưu ghi nhớ sở thích âm nhạc lâu dài", "mutation { addAgentMemory(memoryType: \"fact\", content: \"Thích nhạc Jazz\") { ok id contextNodeId } }"),
                ex("保存一条长期用户偏好记忆", "mutation { addAgentMemory(memoryType: \"preference\", content: \"喜欢City Pop\") { ok id contextNodeId } }"),
            ], "librarian.deleteAgentMemory", true, vec!["memoryType"]),
            op_desc("deleteAgentMemory", ProtoOpKind::Mutation, SideEffectHint::SeIrreversible, "Delete a specific memory item by ID and tombstone in SqliteContextStore.", vec![
                ex("Delete a memory entry by ID", "mutation { deleteAgentMemory(id: \"m1\") { ok id } }"),
                ex("Xoá một mục ghi nhớ theo ID", "mutation { deleteAgentMemory(id: \"m1\") { ok id } }"),
                ex("根据ID删除一条记忆", "mutation { deleteAgentMemory(id: \"m1\") { ok id } }"),
            ], "", true, vec!["id"]),
            op_desc("clearAgentMemories", ProtoOpKind::Mutation, SideEffectHint::SeIrreversible, "Wipe all long-term agent memories (requires ApprovalGate when called by agent).", vec![
                ex("Clear all long-term agent memories", "mutation { clearAgentMemories { ok } }"),
                ex("Xoá toàn bộ bộ nhớ dài hạn của AI", "mutation { clearAgentMemories { ok } }"),
                ex("清空所有AI长期记忆", "mutation { clearAgentMemories { ok } }"),
            ], "", true, vec![]),
            op_desc("learnReasoning", ProtoOpKind::Mutation, SideEffectHint::SeNone, "Agent tool: record a problem-solution lesson into agent memory and SqliteContextStore.", vec![
                ex("Store problem-solution reasoning lesson", "mutation { learnReasoning(problem: \"Missing LRC\", solution: \"Use webSearch\") { ok id contextNodeId text } }"),
                ex("Ghi lại bài học kinh nghiệm xử lý lỗi", "mutation { learnReasoning(problem: \"Lỗi tìm lời\", solution: \"Dùng webSearch\") { ok id text } }"),
                ex("记录问题排查经验到长期推理记忆", "mutation { learnReasoning(problem: \"Missing lyrics\", solution: \"Fallback search\") { ok id text } }"),
            ], "", true, vec!["problem"]),
        ];

        describe_ok(
            "omni-music-librarian",
            Protocol::Custom,
            "librarian-v1",
            SDL,
            operations,
            vec![
                "AgentMemory",
                "ChatSession",
                "TrajectoryEventRec",
                "TrackAnalysisResult",
                "EqAnalysisResult",
            ],
            "5-meta-tool AI Librarian, owner_device_id sessions & SqliteContextStore memory",
            true,
            false,
        )
    }

    async fn query(
        &self,
        request: QueryRequest,
        _scope: CallScope,
    ) -> NgcResult<BoxStream<QueryResponse>> {
        let op = strip_branch(&request.operation, "librarian");
        let mut args = prost_struct_to_map(request.arguments.as_ref());
        let meta = caller_meta_and_sanitize(&mut args)?;
        let caller_perm = meta.room_caller_perm.clone();

        match op {
            "getChatSession" => {
                let session_id = req_str(&args, &["sessionId", "session_id"])?;
                let dev_id = Self::resolve_device_id(&args, &meta);
                let msgs = self
                    .handles
                    .with_db_conn(|conn| {
                        crate::agent::get_chat_session_with_conn(
                            conn,
                            &session_id,
                            dev_id.as_deref(),
                            caller_perm.as_deref(),
                        )
                    })
                    .map_err(ngc_from_domain_err)?;
                let rows = msgs
                    .into_iter()
                    .map(|m| {
                        serde_json::to_value(m)
                            .map_err(|e| ngc_invalid(format!("serialize error: {e}")))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                ok_object_stream(rows)
            }
            "listChatSessions" => {
                let limit = arg_u32(&args, &["limit"]);
                let dev_id = Self::resolve_device_id(&args, &meta);
                let sessions = self
                    .handles
                    .with_db_conn(|conn| {
                        crate::agent::list_chat_sessions_with_conn(
                            conn,
                            limit,
                            dev_id.as_deref(),
                            caller_perm.as_deref(),
                        )
                    })
                    .map_err(ngc_from_domain_err)?;
                let rows = sessions
                    .into_iter()
                    .map(|s| {
                        serde_json::to_value(s)
                            .map_err(|e| ngc_invalid(format!("serialize error: {e}")))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                ok_object_stream(rows)
            }
            "getSessionTrajectory" => {
                let session_id = req_str(&args, &["sessionId", "session_id"])?;
                let limit = arg_usize(&args, &["limit"]);
                let dev_id = Self::resolve_device_id(&args, &meta);
                let events = self
                    .handles
                    .with_db_conn(|conn| {
                        crate::agent::get_session_trajectory_with_conn(
                            conn,
                            &session_id,
                            limit,
                            dev_id.as_deref(),
                            caller_perm.as_deref(),
                        )
                    })
                    .map_err(ngc_from_domain_err)?;
                let rows = events
                    .into_iter()
                    .map(|ev| {
                        serde_json::to_value(ev)
                            .map_err(|e| ngc_invalid(format!("serialize error: {e}")))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                ok_object_stream(rows)
            }
            "getAgentMemories" => {
                if meta.is_guest {
                    if !request.foreach.is_empty() {
                        let chunks = (0..request.foreach.len())
                            .map(|i| (i as u32, Vec::new()))
                            .collect();
                        return ok_foreach_stream(chunks);
                    }
                    return ok_object_stream(Vec::new());
                }
                if !request.foreach.is_empty() {
                    let all_mems = self
                        .handles
                        .with_db_reader(|conn| {
                            crate::db::get_all_agent_memories(conn).map_err(|e| e.to_string())
                        })
                        .map_err(ngc_from_domain_err)?;

                    let mut chunks = Vec::with_capacity(request.foreach.len());
                    let track_ids: Vec<Option<String>> = request
                        .foreach
                        .iter()
                        .map(|st| {
                            let m = prost_struct_to_map(st.values.as_ref());
                            arg_str(&m, &["trackId", "track_id", "id"])
                        })
                        .collect();

                    let track_titles: HashMap<String, String> = self
                        .handles
                        .with_db_reader(|conn| {
                            let mut map = HashMap::new();
                            for tid in track_ids.iter().flatten() {
                                if let Ok(Some(t)) = crate::db::get_track_by_id(conn, tid) {
                                    map.insert(tid.clone(), t.title);
                                }
                            }
                            Ok(map)
                        })
                        .map_err(ngc_from_domain_err)?;

                    for (idx, tid_opt) in track_ids.into_iter().enumerate() {
                        let Some(tid) = tid_opt else {
                            chunks.push((idx as u32, Vec::new()));
                            continue;
                        };
                        let title_lower = track_titles
                            .get(&tid)
                            .map(|t| t.trim().to_ascii_lowercase())
                            .filter(|t| !t.is_empty());

                        let mut matched_rows = Vec::new();
                        for mem in &all_mems {
                            let content_lower = mem.content.to_ascii_lowercase();
                            let hit = mem.content.contains(&tid)
                                || title_lower
                                    .as_ref()
                                    .is_some_and(|tl| content_lower.contains(tl));
                            if hit {
                                matched_rows.push(json!({
                                    "id": mem.id,
                                    "type": mem.r#type,
                                    "content": mem.content,
                                    "created_at": mem.created_at,
                                    "trackId": tid,
                                    "scope": "GLOBAL",
                                    "contextNodeId": Value::Null
                                }));
                            }
                        }
                        if let Some(store) = self.handles.context_store() {
                            let tenant = gap_core::ids::TenantScope::new(omni_tenant_id());
                            let caller = Self::store_caller_for_meta(&meta);
                            if let (Ok(anchor_id), Ok(about_edge)) = (
                                NodeId::new(format!("track:{tid}")),
                                EdgeType::new("ABOUT_TRACK"),
                            ) {
                                let tq = TraverseQuery {
                                    from: anchor_id.clone(),
                                    edge_types: Some(vec![about_edge]),
                                    direction: Direction::Inbound,
                                    max_depth: 1,
                                    strategy: TraverseStrategy::Bfs,
                                    as_of: None,
                                    scopes: None,
                                    first: 50,
                                    visited_cap: Some(200),
                                    after: None,
                                };
                                if let Ok(trav) = store.traverse(&tenant, &caller, &tq) {
                                    for node in trav.nodes {
                                        if node.id == anchor_id {
                                            continue;
                                        }
                                        let is_track_mem = node
                                            .props
                                            .get("trackId")
                                            .and_then(Value::as_str)
                                            == Some(tid.as_str());
                                        if is_track_mem {
                                            let mem_id = node
                                                .props
                                                .get("memoryId")
                                                .and_then(Value::as_str)
                                                .unwrap_or(node.id.as_str());
                                            let already = matched_rows.iter().any(|r| {
                                                r.get("id").and_then(Value::as_str) == Some(mem_id)
                                            });
                                            if !already {
                                                matched_rows.push(json!({
                                                    "id": mem_id,
                                                    "type": node.props.get("memoryType").and_then(Value::as_str).unwrap_or("note"),
                                                    "content": node.props.get("content").and_then(Value::as_str).unwrap_or(&node.label),
                                                    "created_at": 0,
                                                    "trackId": tid,
                                                    "scope": node.scope.as_str(),
                                                    "contextNodeId": node.id.as_str()
                                                }));
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        chunks.push((idx as u32, matched_rows));
                    }
                    return ok_foreach_stream(chunks);
                }

                let query_filter = arg_str(&args, &["query"]);
                let track_filter = arg_str(&args, &["trackId", "track_id"]);
                let limit = arg_usize(&args, &["limit"]);
                let mems = self
                    .handles
                    .with_db_reader(|conn| {
                        crate::db::get_all_agent_memories(conn).map_err(|e| e.to_string())
                    })
                    .map_err(ngc_from_domain_err)?;

                let ctx_mems = self.collect_visible_context_memories(&meta);
                let ctx_by_id: HashMap<String, Value> = ctx_mems
                    .iter()
                    .filter_map(|v| {
                        v.get("id")
                            .and_then(Value::as_str)
                            .map(|id| (id.to_owned(), v.clone()))
                    })
                    .collect();

                let mut combined: Vec<Value> = mems
                    .into_iter()
                    .map(|m| {
                        if let Some(ctx_row) = ctx_by_id.get(&m.id) {
                            let mut merged = ctx_row.clone();
                            if let Some(obj) = merged.as_object_mut() {
                                obj.insert("created_at".to_owned(), json!(m.created_at));
                            }
                            merged
                        } else {
                            json!({
                                "id": m.id,
                                "type": m.r#type,
                                "content": m.content,
                                "created_at": m.created_at,
                                "trackId": Value::Null,
                                "scope": "GLOBAL",
                                "contextNodeId": Value::Null
                            })
                        }
                    })
                    .collect();

                for ctx_row in ctx_mems {
                    let cid = ctx_row.get("id").and_then(Value::as_str).unwrap_or("");
                    if !cid.is_empty()
                        && !combined
                            .iter()
                            .any(|r| r.get("id").and_then(Value::as_str) == Some(cid))
                    {
                        combined.push(ctx_row);
                    }
                }

                let mut rows: Vec<Value> = combined
                    .into_iter()
                    .filter(|row| {
                        let content = row.get("content").and_then(Value::as_str).unwrap_or("");
                        let q_ok = query_filter.as_ref().is_none_or(|q| {
                            content.to_lowercase().contains(&q.to_lowercase())
                        });
                        let t_ok = track_filter.as_ref().is_none_or(|tid| {
                            row.get("trackId").and_then(Value::as_str) == Some(tid.as_str())
                                || content.contains(tid)
                        });
                        q_ok && t_ok
                    })
                    .collect();

                if let Some(lim) = limit {
                    rows.truncate(lim);
                }
                ok_object_stream(rows)
            }
            "analyzeTrack" => {
                let title = req_str(&args, &["title"])?;
                let artist = req_str(&args, &["artist"])?;
                let raw_model = arg_str(&args, &["model"]).unwrap_or_default();
                let raw_key = arg_str(&args, &["apiKey", "api_key"]).unwrap_or_default();
                let base_opt = arg_str(&args, &["apiBaseUrl", "api_base_url"]);
                let (model, api_base_url) = self.resolve_model_and_base(&raw_model, base_opt.as_deref());
                let api_key = crate::secrets::resolve_api_key(&raw_key);

                let text = crate::commands::ai::analyze_track_with_ctx(
                    self.handles.app_handle.as_ref(),
                    &self.handles.app_data_dir(),
                    title,
                    artist,
                    model,
                    api_key,
                    api_base_url,
                    arg_str(&args, &["trackId", "track_id"]),
                    arg_str(&args, &["filePath", "file_path"]),
                    arg_str(&args, &["videoId", "video_id"]),
                )
                .await
                .map_err(ngc_from_domain_err)?;
                ok_single_object_stream(Some(json!({ "analysis": text })))
            }
            "analyzeEq" => {
                let title = req_str(&args, &["title"])?;
                let artist = req_str(&args, &["artist"])?;
                let album = arg_str(&args, &["album"]).unwrap_or_default();
                let genre = arg_str(&args, &["genre"]).unwrap_or_default();
                let raw_model = arg_str(&args, &["model"]).unwrap_or_default();
                let raw_key = arg_str(&args, &["apiKey", "api_key"]).unwrap_or_default();
                let base_opt = arg_str(&args, &["apiBaseUrl", "api_base_url"]);
                let (model, api_base_url) = self.resolve_model_and_base(&raw_model, base_opt.as_deref());
                let api_key = crate::secrets::resolve_api_key(&raw_key);

                let app_opt = self.handles.app_handle.as_ref();
                let db_guard = app_opt.and_then(|a| a.try_state::<crate::db::DbState>());
                let db_ref = db_guard
                    .as_deref()
                    .or(self.handles.headless_db.as_deref());

                let res = crate::commands::ai::analyze_eq_with_ctx(
                    app_opt,
                    &self.handles.app_data_dir(),
                    db_ref,
                    title,
                    artist,
                    album,
                    genre,
                    model,
                    api_key,
                    api_base_url,
                    arg_str(&args, &["trackId", "track_id"]),
                )
                .await
                .map_err(ngc_from_domain_err)?;
                ok_single_object_stream(Some(res))
            }
            other => Err(ngc_invalid(format!("unknown librarian query `{other}`"))),
        }
    }

    async fn mutate(
        &self,
        request: MutateRequest,
        _scope: CallScope,
    ) -> NgcResult<MutateResponse> {
        let op = strip_branch(&request.operation, "librarian");
        let mut args = prost_struct_to_map(request.arguments.as_ref());
        let meta = caller_meta_and_sanitize(&mut args)?;
        let caller_perm = meta.room_caller_perm.clone();

        match op {
            "agentChat" => {
                let prompt = req_str(&args, &["prompt", "message"])?;
                let session_id = arg_str(&args, &["sessionId", "session_id"]).unwrap_or_default();
                let dev_id = Self::resolve_device_id(&args, &meta);
                let requested_target_dev =
                    arg_str(&args, &["targetDeviceId", "target_device_id"])
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty());

                let context_json = arg_str(&args, &["contextJson", "context_json"]);
                let agent_model =
                    arg_str(&args, &["agentModel", "agent_model"]).unwrap_or_default();
                let api_base_url =
                    arg_str(&args, &["apiBaseUrl", "api_base_url"]).unwrap_or_default();
                let api_key = arg_str(&args, &["apiKey", "api_key"]).unwrap_or_default();
                let eff_perm = if meta.is_desktop_ipc {
                    "write"
                } else {
                    meta.permission.as_str()
                };
                let resolved_dev =
                    crate::db::resolve_chat_caller_device(dev_id.as_deref(), Some(eff_perm))
                        .map_err(ngc_from_domain_err)?
                        .to_owned();
                let norm_sid = crate::agent::normalize_a2a_session_id(
                    &session_id,
                    eff_perm,
                    &resolved_dev,
                );

                let client_ip = meta
                    .client_ip
                    .parse::<std::net::IpAddr>()
                    .unwrap_or(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
                let mut caller = if meta.is_desktop_ipc {
                    crate::gap_gateway::caller_ctx::OmniCallerCtx::desktop(client_ip)
                } else if meta.is_guest {
                    crate::gap_gateway::caller_ctx::OmniCallerCtx::guest(client_ip)
                } else if let Some(ref pdev) = meta.paired_device_id {
                    crate::gap_gateway::caller_ctx::OmniCallerCtx::paired(
                        pdev.clone(),
                        meta.permission.clone(),
                        client_ip,
                    )
                } else if meta.permission == "write" {
                    crate::gap_gateway::caller_ctx::OmniCallerCtx::admin_web(client_ip)
                } else {
                    crate::gap_gateway::caller_ctx::OmniCallerCtx::paired(
                        "anonymous",
                        meta.permission.clone(),
                        client_ip,
                    )
                };
                if !meta.is_desktop_ipc
                    && caller.paired_device_id.is_none()
                    && !resolved_dev.is_empty()
                    && !resolved_dev.eq_ignore_ascii_case("desktop")
                    && resolved_dev != "anonymous"
                {
                    caller.paired_device_id = Some(resolved_dev.clone());
                }
                let resolved_target_dev = crate::agent::resolve_agent_chat_target_device(
                    requested_target_dev.as_deref(),
                    &resolved_dev,
                    &caller,
                )
                .map_err(ngc_from_domain_err)?;
                caller.action_target_device_id = Some(resolved_target_dev.clone());

                if request.dry_run {
                    return mutate_dry_run_ok(json!({
                        "wouldChatSession": norm_sid,
                        "deviceId": resolved_dev,
                        "targetDeviceId": resolved_target_dev
                    }));
                }

                let has_configured_settings =
                    self.handles.app_data_dir().join("settings.json").is_file();
                let should_invoke_gap_chat = self.handles.gap_engine().is_some()
                    && (self.handles.app_handle.is_some()
                        || has_configured_settings
                        || !api_base_url.trim().is_empty()
                        || !agent_model.trim().is_empty());

                if should_invoke_gap_chat {
                    if let Some(engine) = self.handles.gap_engine() {
                        let room_member_token =
                            arg_str(&args, &["roomMemberToken", "room_member_token"])
                                .map(|s| s.trim().to_owned())
                                .filter(|s| !s.is_empty())
                                .or_else(|| meta.room_member_token.clone());
                        if let Some(ref tok) = room_member_token {
                            crate::secrets::register_redactor_secret(tok);
                            engine.register_secret(tok);
                        }
                        caller.room_member_token = room_member_token;

                        let reply = crate::agent::agent_chat_with_gap(
                            Arc::clone(&self.handles),
                            engine,
                            crate::agent::AgentChatInput {
                                session_id: norm_sid.clone(),
                                prompt,
                                context_json,
                                agent_model,
                                api_base_url,
                                api_key,
                                device_id: dev_id,
                                target_device_id: Some(resolved_target_dev.clone()),
                                caller,
                                clarification_auto: false,
                            },
                            None,
                        )
                        .await
                        .map_err(ngc_from_domain_err)?;

                        return mutate_ok(
                            json!({
                                "reply": reply,
                                "sessionId": norm_sid,
                                "ownerDeviceId": resolved_dev,
                                "targetDeviceId": resolved_target_dev
                            }),
                            "",
                        );
                    }
                }

                // Headless M3 validation path (no AppHandle and no explicit LLM base URL/model).
                self.handles
                    .with_db_conn(|conn| {
                        crate::db::verify_chat_session_ownership(
                            conn,
                            &norm_sid,
                            &resolved_dev,
                            Some(eff_perm),
                        )?;
                        crate::db::save_chat_message_scoped(
                            conn,
                            &norm_sid,
                            "user",
                            &prompt,
                            None,
                            &resolved_dev,
                        )
                        .map_err(|e| e.to_string())
                    })
                    .map_err(ngc_from_domain_err)?;
                mutate_ok(
                    json!({
                        "sessionId": norm_sid,
                        "ownerDeviceId": resolved_dev,
                        "targetDeviceId": resolved_target_dev,
                        "reply": "Headless agent session validated"
                    }),
                    "",
                )
            }
            "deleteChatSession" => {
                let session_id = req_str(&args, &["sessionId", "session_id"])?;
                let dev_id = Self::resolve_device_id(&args, &meta);
                if request.dry_run {
                    return mutate_dry_run_ok(json!({ "wouldDeleteSession": session_id }));
                }
                self.handles
                    .with_db_conn(|conn| {
                        crate::agent::delete_chat_session_with_conn(
                            conn,
                            &session_id,
                            dev_id.as_deref(),
                            caller_perm.as_deref(),
                        )
                    })
                    .map_err(ngc_from_domain_err)?;
                self.handles
                    .emit_event("agent-chat-sessions-changed", json!({ "action": "delete" }));
                mutate_ok(json!({ "ok": true, "sessionId": session_id }), "")
            }
            "undoLastAgentAction" => {
                let entry_id = arg_i64(&args, &["entryId", "entry_id"]);
                if request.dry_run {
                    return mutate_dry_run_ok(json!({ "wouldUndoEntryId": entry_id }));
                }
                let app_opt = self.handles.app_handle.as_ref();
                let msg = self
                    .handles
                    .with_db_conn(|conn| {
                        let emit = |ev: &str, val: Value| {
                            self.handles.emit_event(ev, val);
                        };
                        if let Some(eid) = entry_id {
                            crate::agent::undo_entry_by_id_with_emitter(conn, eid, app_opt, emit)
                        } else {
                            crate::agent::undo_last_action_with_emitter(conn, app_opt, emit)
                        }
                    })
                    .map_err(ngc_from_domain_err)?;
                self.handles.emit_event("library-updated", Value::Null);
                self.handles
                    .emit_event("metadata_fixed", json!("undo_action"));
                mutate_ok(json!({ "message": msg }), "")
            }
            "saveAgentMessage" => {
                let session_id = req_str(&args, &["sessionId", "session_id"])?;
                let content = req_str(&args, &["content"])?;
                let dev_id = Self::resolve_device_id(&args, &meta);
                if request.dry_run {
                    return mutate_dry_run_ok(json!({ "wouldSaveToSession": session_id }));
                }
                self.handles
                    .with_db_conn(|conn| {
                        crate::agent::save_agent_message_with_conn(
                            conn,
                            &session_id,
                            &content,
                            dev_id.as_deref(),
                            caller_perm.as_deref(),
                        )
                    })
                    .map_err(ngc_from_domain_err)?;
                self.handles
                    .emit_event("agent-chat-sessions-changed", json!({ "action": "message" }));
                mutate_ok(json!({ "ok": true, "sessionId": session_id }), "")
            }
            "processDownloadFollowup" => {
                Self::require_desktop(&meta, "processDownloadFollowup")?;
                let session_id = req_str(&args, &["sessionId", "session_id"])?;
                let success_tracks =
                    arg_string_vec(&args, &["successTracks", "success_tracks"]).unwrap_or_default();
                let target_playlist =
                    arg_str(&args, &["targetPlaylist", "target_playlist"]).unwrap_or_default();
                let url = req_str(&args, &["url"])?;
                let dev_id = Self::resolve_device_id(&args, &meta);
                if request.dry_run {
                    return mutate_dry_run_ok(json!({
                        "wouldProcessFollowup": session_id,
                        "targetPlaylist": target_playlist
                    }));
                }

                let message_opt = self
                    .handles
                    .with_db_conn(|conn| {
                        crate::agent::process_download_followup_with_conn(
                            conn,
                            &session_id,
                            success_tracks,
                            &target_playlist,
                            &url,
                            dev_id.as_deref(),
                        )
                    })
                    .map_err(ngc_from_domain_err)?;

                if let Some(ref message) = message_opt {
                    self.handles.emit_event(
                        "omni-agent-system-response",
                        json!({
                            "role": "agent",
                            "content": message,
                            "session_id": session_id,
                        }),
                    );
                    self.handles
                        .emit_event("metadata_fixed", json!("playlist_updated"));
                }
                mutate_ok(json!({ "ok": true, "message": message_opt }), "")
            }
            "addAgentMemory" => {
                let mem_type = req_str(&args, &["memoryType", "memory_type", "type"])?;
                let content = req_str(&args, &["content"])?;
                let scope_arg = arg_str(&args, &["scope"]);
                let track_id = arg_str(&args, &["trackId", "track_id"]);
                let supersedes = arg_str(&args, &["supersedesId", "supersedes_id"]);
                let use_private = match scope_arg
                    .as_deref()
                    .map(|s| s.trim().to_ascii_lowercase())
                    .as_deref()
                {
                    Some("private") => true,
                    Some("global") => false,
                    _ => !meta.is_desktop_ipc && meta.permission != "write",
                };
                if request.dry_run {
                    return mutate_dry_run_ok(json!({
                        "wouldAddMemory": mem_type,
                        "scope": if use_private { "private" } else { "global" }
                    }));
                }

                // Private memories live exclusively in SqliteContextStore (ScopeSpec::Private)
                // so other callers/devices can never read them from the global SQLite table.
                let mem_id = if use_private {
                    let raw = uuid::Uuid::new_v4().simple().to_string();
                    format!("priv_{}", &raw[..12])
                } else {
                    self.handles
                        .with_db_conn(|conn| {
                            crate::db::add_agent_memory(conn, &mem_type, &content)
                                .map_err(|e| e.to_string())?;
                            conn.query_row(
                                "SELECT id FROM agent_memory WHERE rowid = last_insert_rowid()",
                                [],
                                |row| row.get::<_, String>(0),
                            )
                            .map_err(|e| e.to_string())
                        })
                        .map_err(ngc_from_domain_err)?
                };

                let effective_scope = if use_private {
                    Some("private")
                } else {
                    Some("global")
                };
                let node_id = self.sync_memory_to_context_store(MemorySyncArgs {
                    meta: &meta,
                    mem_id: &mem_id,
                    memory_type: &mem_type,
                    content: &content,
                    scope_arg: effective_scope,
                    track_id: track_id.as_deref(),
                    supersedes_raw: supersedes.as_deref(),
                });

                self.handles
                    .emit_event("agent-memories-changed", json!({ "action": "add" }));
                mutate_ok(
                    json!({
                        "ok": true,
                        "id": mem_id,
                        "contextNodeId": node_id
                    }),
                    format!("mem:{mem_id}"),
                )
            }
            "deleteAgentMemory" => {
                let id = arg_str(&args, &["id"])
                    .or_else(|| {
                        arg_str(&args, &["compensationToken", "compensation_token"])
                            .and_then(|t| t.strip_prefix("mem:").map(str::to_owned))
                    })
                    .or_else(|| {
                        args.get("originalArguments")
                            .and_then(Value::as_object)
                            .and_then(|orig| arg_str(orig, &["id"]))
                    })
                    .ok_or_else(|| ngc_invalid("missing required id argument"))?;
                if request.dry_run {
                    return mutate_dry_run_ok(json!({ "wouldDeleteMemory": id }));
                }
                if !id.starts_with("priv_") {
                    self.handles
                        .with_db_conn(|conn| {
                            crate::db::delete_agent_memory(conn, &id).map_err(|e| e.to_string())
                        })
                        .map_err(ngc_from_domain_err)?;
                }
                let _ = self.tombstones_for_delete(&meta, &id);
                self.handles
                    .emit_event("agent-memories-changed", json!({ "action": "delete" }));
                mutate_ok(json!({ "ok": true, "id": id }), "")
            }
            "clearAgentMemories" => {
                if request.dry_run {
                    return mutate_dry_run_ok(json!({ "wouldClearAllMemories": true }));
                }
                let existing_ids: Vec<String> = self
                    .handles
                    .with_db_conn(|conn| {
                        let list =
                            crate::db::get_all_agent_memories(conn).map_err(|e| e.to_string())?;
                        crate::db::clear_agent_memories(conn).map_err(|e| e.to_string())?;
                        Ok(list.into_iter().map(|m| m.id).collect())
                    })
                    .map_err(ngc_from_domain_err)?;
                for mid in existing_ids {
                    let _ = self.tombstones_for_delete(&meta, &mid);
                }
                for ctx_row in self.collect_visible_context_memories(&meta) {
                    if let Some(cid) = ctx_row.get("id").and_then(Value::as_str) {
                        let _ = self.tombstones_for_delete(&meta, cid);
                    }
                }
                self.handles
                    .emit_event("agent-memories-changed", json!({ "action": "clear" }));
                mutate_ok(json!({ "ok": true }), "")
            }
            "learnReasoning" => {
                let problem = req_str(&args, &["problem"])?;
                let solution = req_str(&args, &["solution"])?;
                let scope_arg = arg_str(&args, &["scope"]);
                let supersedes = arg_str(&args, &["supersedesId", "supersedes_id"]);
                let use_private = match scope_arg
                    .as_deref()
                    .map(|s| s.trim().to_ascii_lowercase())
                    .as_deref()
                {
                    Some("private") => true,
                    Some("global") => false,
                    _ => !meta.is_desktop_ipc && meta.permission != "write",
                };
                let text = format!(
                    "[Sai lầm/Vấn đề]: {problem}\n[Bài học/Giải pháp]: {solution}"
                );
                if request.dry_run {
                    return mutate_dry_run_ok(json!({ "wouldLearnReasoning": text }));
                }
                let mem_id = if use_private {
                    let raw = uuid::Uuid::new_v4().simple().to_string();
                    format!("priv_{}", &raw[..12])
                } else {
                    self.handles
                        .with_db_conn(|conn| {
                            crate::db::add_agent_memory(conn, "reasoning", &text)
                                .map_err(|e| e.to_string())?;
                            conn.query_row(
                                "SELECT id FROM agent_memory WHERE rowid = last_insert_rowid()",
                                [],
                                |row| row.get::<_, String>(0),
                            )
                            .map_err(|e| e.to_string())
                        })
                        .map_err(ngc_from_domain_err)?
                };

                let effective_scope = if use_private {
                    Some("private")
                } else {
                    Some("global")
                };
                let node_id = self.sync_memory_to_context_store(MemorySyncArgs {
                    meta: &meta,
                    mem_id: &mem_id,
                    memory_type: "reasoning",
                    content: &text,
                    scope_arg: effective_scope,
                    track_id: None,
                    supersedes_raw: supersedes.as_deref(),
                });
                self.handles
                    .emit_event("agent-memories-changed", json!({ "action": "learn" }));
                mutate_ok(
                    json!({
                        "ok": true,
                        "id": mem_id,
                        "contextNodeId": node_id,
                        "text": text
                    }),
                    "",
                )
            }
            other => Err(ngc_invalid(format!("unknown librarian mutation `{other}`"))),
        }
    }
}
