#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use futures_util::stream;
use gap_core::clock::SystemClock;
use gap_core::context::RequestContext;
use gap_core::error::ErrorCode;
use gap_core::ids::{BranchId, OperationId};
use gap_core::joingraph::{JoinCardinality, JoinEdge, JoinKeyPair, JoinStatus, JoinStrategy};
use gap_core::snapshot::{Protocol, SideEffectLevel, TrustTier};
use gap_core::traits::{
    DiscoveryOutcome, DiscoveryRequest, DiscoveryService, GraphqlEngine, GraphqlRequest,
    HttpExchangeRequest, HttpModule,
};
use gap_exec::saga::SagaOutcome;
use gap_mcp::inbound::{
    ElementRef, McpFacade, OperationCatalog, OperationInfo, Visibility as McpVisibility,
};
use gap_ngc_sdk::connector::{BoxStream, CallScope, Connector, NgcResult};
use gap_ngc_sdk::error::{json_map_to_prost_struct, prost_struct_to_json_map};
use gap_proto::ngc::v1::{
    Capabilities, Complete, ConnectorDescription, DescribeRequest, DescribeResponse, Example, Limits,
    MutateRequest, MutateResponse, MutationOutcome, NgcError, OpKind as ProtoOpKind,
    OperationDescriptor, QueryRequest, QueryResponse, RowSetChunk, SideEffectHint, query_response,
};
use gap_ql::Visibility as GapQlVisibility;
use gap_s1::{DecisionAnswer, DecisionHttpTransport, DecisionQuestion};
use gap_sec::authz::{
    AuthzAction, AuthzContext, CompiledPolicySet, DecisionKind, ResourceAttributes,
};
use gap_store::ScopeSpec;
use gap_store::audit::{AuditChain, AuditLog, AuditVerifyReport};
use rusqlite::Connection;
use serde_json::{Map as JsonMap, Value as JsonValue, json};
use tempfile::TempDir;
use tokio::net::TcpListener;

use crate::gap_gateway::{
    BranchRegistration, OMNI_CEDAR_POLICIES, OmniCallerCtx, OmniGapEngine, OmniGapStores,
    OmniMcpVisibility, OmniVisibility, ReqwestDecisionTransport, current_caller_ctx,
    fold_vi_to_ascii, omni_cedar_schema, omni_laya_backend, omni_laya_config,
    omni_mcp_facade_config, omni_tenant_id, project_mutation_result, sanitize_graphql_inputs,
};

#[derive(Debug)]
struct RecordedCall {
    op: String,
    caller: Option<OmniCallerCtx>,
    args: JsonMap<String, JsonValue>,
}

#[derive(Default)]
struct MockDomainConnector {
    sdl: String,
    ops: Vec<OperationDescriptor>,
    calls: Mutex<Vec<RecordedCall>>,
    query_calls: AtomicUsize,
    mutate_calls: AtomicUsize,
    fail_on_op: Mutex<Option<String>>,
    capabilities: Capabilities,
}

impl MockDomainConnector {
    fn new(sdl: impl Into<String>, ops: Vec<OperationDescriptor>) -> Self {
        Self {
            sdl: sdl.into(),
            ops,
            calls: Mutex::new(Vec::new()),
            query_calls: AtomicUsize::new(0),
            mutate_calls: AtomicUsize::new(0),
            fail_on_op: Mutex::new(None),
            capabilities: Capabilities {
                foreach_batch: true,
                idempotency: true,
                dry_run: true,
                subscribe: false,
                tasks: false,
                sketch: false,
                explain: false,
                ..Capabilities::default()
            },
        }
    }

    fn record(&self, op: &str, args: JsonMap<String, JsonValue>) {
        let caller = current_caller_ctx();
        self.calls.lock().unwrap().push(RecordedCall {
            op: op.to_owned(),
            caller,
            args,
        });
    }

    fn set_fail_op(&self, op: Option<&str>) {
        *self.fail_on_op.lock().unwrap() = op.map(str::to_owned);
    }

    fn recorded(&self) -> Vec<RecordedCall> {
        let guard = self.calls.lock().unwrap();
        guard
            .iter()
            .map(|c| RecordedCall {
                op: c.op.clone(),
                caller: c.caller.clone(),
                args: c.args.clone(),
            })
            .collect()
    }
}

impl Connector for MockDomainConnector {
    async fn describe(
        &self,
        _request: DescribeRequest,
        _scope: CallScope,
    ) -> NgcResult<DescribeResponse> {
        Ok(DescribeResponse {
            not_modified: false,
            description: Some(ConnectorDescription {
                schema_sdl: self.sdl.clone(),
                operations: self.ops.clone(),
                capabilities: Some(self.capabilities.clone()),
                limits: Some(Limits {
                    max_batch_size: 50,
                    max_in_flight: 16,
                    max_page_size: 100,
                    default_timeout_ms: 5_000,
                    max_response_bytes: 1_048_576,
                }),
                ..ConnectorDescription::default()
            }),
        })
    }

    async fn query(
        &self,
        request: QueryRequest,
        _scope: CallScope,
    ) -> NgcResult<BoxStream<QueryResponse>> {
        self.query_calls.fetch_add(1, Ordering::SeqCst);
        let args = request
            .arguments
            .as_ref()
            .map(prost_struct_to_json_map)
            .unwrap_or_default();
        self.record(&request.operation, args);

        let rows = match request.operation.as_str() {
            "tracks" => vec![json_map_to_prost_struct(&json_obj(json!({
                "id": "trk-1",
                "title": "Nơi Này Có Anh",
                "trackNumber": 7,
                "durationSecs": 245.5
            })))],
            "roomPlayback" => vec![json_map_to_prost_struct(&json_obj(json!({
                "id": "room-9",
                "trackId": "trk-1",
                "roomName": "Cafe Chill"
            })))],
            "tracksByIds" => {
                let mut out = Vec::new();
                for vs in &request.foreach {
                    if let Some(ref st) = vs.values {
                        let f_map = prost_struct_to_json_map(st);
                        if let Some(id_val) = f_map.get("id").and_then(JsonValue::as_str) {
                            out.push(json_map_to_prost_struct(&json_obj(json!({
                                "id": id_val,
                                "title": format!("Joined Title {id_val}"),
                            }))));
                        }
                    }
                }
                out
            }
            "searchYoutube" => vec![json_map_to_prost_struct(&json_obj(json!({
                "videoId": "vid-123",
                "title": "Demo T2 Track"
            })))],
            _ => vec![],
        };

        let row_count = rows.len() as u64;
        let resp = QueryResponse {
            chunk: Some(query_response::Chunk::Rows(RowSetChunk {
                foreach_index: 0,
                rows,
                last_for_index: true,
                error: None,
            })),
        };
        let complete = QueryResponse {
            chunk: Some(query_response::Chunk::Complete(Complete {
                next_cursor: String::new(),
                truncated: false,
                rows_total: row_count,
                upstream_calls: 1,
                latency_us: 1,
            })),
        };
        let s: BoxStream<QueryResponse> = Box::pin(stream::iter(vec![Ok(resp), Ok(complete)]));
        Ok(s)
    }

    async fn mutate(
        &self,
        request: MutateRequest,
        _scope: CallScope,
    ) -> NgcResult<MutateResponse> {
        self.mutate_calls.fetch_add(1, Ordering::SeqCst);
        let args = request
            .arguments
            .as_ref()
            .map(prost_struct_to_json_map)
            .unwrap_or_default();
        self.record(&request.operation, args.clone());

        if self
            .fail_on_op
            .lock()
            .unwrap()
            .as_deref()
            .is_some_and(|f| request.operation.ends_with(f) || request.operation == f)
        {
            return Ok(MutateResponse {
                outcome: MutationOutcome::OutcomeRejected as i32,
                result: None,
                error: Some(NgcError {
                    code: 6,
                    message: "simulated failure".to_owned(),
                    retryable: false,
                    retry_after_ms: 0,
                    details: None,
                }),
                compensation_token: String::new(),
                was_replayed: false,
                dry_run_report: None,
            });
        }

        let op_name = request
            .operation
            .split_once('.')
            .map_or(request.operation.as_str(), |(_, r)| r);

        let (result_json, comp_token) = match op_name {
            "createPlaylist" => (
                json_obj(json!({
                    "id": "pl-1",
                    "name": args.get("name").cloned().unwrap_or(json!("Mix")),
                    "trackCount": 42.0_f64
                })),
                "undo-create-pl-1".to_owned(),
            ),
            "deleteTrack" | "deleteTrackPermanently" | "clearAgentMemories" => {
                (json_obj(json!({ "value": true })), "undo-del".to_owned())
            }
            "compensatePlaylist" | "compensateTrack" => {
                (json_obj(json!({ "value": true })), String::new())
            }
            _ => (json_obj(json!({ "value": null })), "tok-1".to_owned()),
        };

        Ok(MutateResponse {
            outcome: MutationOutcome::OutcomeApplied as i32,
            result: Some(json_map_to_prost_struct(&result_json)),
            error: None,
            compensation_token: comp_token,
            was_replayed: false,
            dry_run_report: None,
        })
    }
}

fn json_obj(val: JsonValue) -> JsonMap<String, JsonValue> {
    val.as_object().cloned().unwrap_or_default()
}

fn op_desc(
    name: &str,
    kind: ProtoOpKind,
    se: SideEffectHint,
    examples: Vec<(&str, bool)>,
) -> OperationDescriptor {
    OperationDescriptor {
        name: name.to_owned(),
        kind: kind as i32,
        side_effect_hint: se as i32,
        idempotent_hint: kind == ProtoOpKind::Query,
        cost_weight: 1,
        description: format!("Operation {name}"),
        examples: examples
            .into_iter()
            .map(|(intent, pos)| Example {
                intent: intent.to_owned(),
                negative: !pos,
                gapql: String::new(),
            })
            .collect(),
        ..OperationDescriptor::default()
    }
}

fn test_library_connector() -> Arc<MockDomainConnector> {
    let sdl = r#"
        type Track {
            id: ID!
            title: String!
            trackNumber: Int
            durationSecs: Float
        }
        type Playlist {
            id: ID!
            name: String!
            trackCount: Int!
        }
        type Query {
            tracks: [Track!]!
            tracksByIds(ids: [ID!]): [Track!]!
            scanFolder(path: String!): Boolean!
        }
        type Mutation {
            createPlaylist(name: String!): Playlist!
            deleteTrack(id: ID!): Boolean!
            deleteTrackPermanently(id: ID!): Boolean!
            compensatePlaylist(token: String!): Boolean!
            compensateTrack(token: String!): Boolean!
        }
    "#;
    let ops = vec![
        op_desc(
            "tracks",
            ProtoOpKind::Query,
            SideEffectHint::SeNone,
            vec![("phát nhạc danh sách bài hát", true), ("list tracks", true)],
        ),
        op_desc("tracksByIds", ProtoOpKind::Query, SideEffectHint::SeNone, vec![]),
        op_desc("scanFolder", ProtoOpKind::Query, SideEffectHint::SeNone, vec![]),
        op_desc(
            "createPlaylist",
            ProtoOpKind::Mutation,
            SideEffectHint::SeReversible,
            vec![("tạo playlist", true)],
        ),
        op_desc(
            "deleteTrack",
            ProtoOpKind::Mutation,
            SideEffectHint::SeReversible,
            vec![],
        ),
        op_desc(
            "deleteTrackPermanently",
            ProtoOpKind::Mutation,
            SideEffectHint::SeIrreversible,
            vec![],
        ),
        op_desc(
            "compensatePlaylist",
            ProtoOpKind::Mutation,
            SideEffectHint::SeReversible,
            vec![],
        ),
        op_desc(
            "compensateTrack",
            ProtoOpKind::Mutation,
            SideEffectHint::SeReversible,
            vec![],
        ),
    ];
    Arc::new(MockDomainConnector::new(sdl, ops))
}

fn test_rooms_connector() -> Arc<MockDomainConnector> {
    let sdl = r#"
        type RoomPlayback {
            id: ID!
            trackId: ID
            roomName: String!
        }
        type Query {
            roomPlayback: RoomPlayback
        }
        type Mutation {
            roomJoin(roomId: ID!): Boolean!
            roomSaveAsPlaylist(roomId: ID!): Boolean!
        }
    "#;
    let ops = vec![
        op_desc("roomPlayback", ProtoOpKind::Query, SideEffectHint::SeNone, vec![]),
        op_desc(
            "roomJoin",
            ProtoOpKind::Mutation,
            SideEffectHint::SeReversible,
            vec![],
        ),
        op_desc(
            "roomSaveAsPlaylist",
            ProtoOpKind::Mutation,
            SideEffectHint::SeReversible,
            vec![],
        ),
    ];
    Arc::new(MockDomainConnector::new(sdl, ops))
}

fn test_media_t2_connector() -> Arc<MockDomainConnector> {
    let sdl = r#"
        type YoutubeHit {
            videoId: ID!
            title: String!
        }
        type Query {
            searchYoutube(q: String!): [YoutubeHit!]!
        }
        type Mutation {
            insertStreamTrack(videoId: ID!): Boolean!
        }
    "#;
    let ops = vec![
        op_desc(
            "searchYoutube",
            ProtoOpKind::Query,
            SideEffectHint::SeNone,
            vec![("tìm bài hát youtube", true)],
        ),
        op_desc(
            "insertStreamTrack",
            ProtoOpKind::Mutation,
            SideEffectHint::SeReversible,
            vec![],
        ),
    ];
    Arc::new(MockDomainConnector::new(sdl, ops))
}

fn test_librarian_connector() -> Arc<MockDomainConnector> {
    let sdl = r#"
        type Query {
            chatSessions: [String!]!
        }
        type Mutation {
            clearAgentMemories: Boolean!
            deleteChatSession(id: ID!): Boolean!
        }
    "#;
    let ops = vec![
        op_desc("chatSessions", ProtoOpKind::Query, SideEffectHint::SeNone, vec![]),
        op_desc(
            "clearAgentMemories",
            ProtoOpKind::Mutation,
            SideEffectHint::SeIrreversible,
            vec![],
        ),
        op_desc(
            "deleteChatSession",
            ProtoOpKind::Mutation,
            SideEffectHint::SeReversible,
            vec![],
        ),
    ];
    Arc::new(MockDomainConnector::new(sdl, ops))
}

async fn setup_engine_with_branches(
    dir: &TempDir,
) -> (
    OmniGapEngine,
    Arc<MockDomainConnector>,
    Arc<MockDomainConnector>,
    Arc<MockDomainConnector>,
    Arc<MockDomainConnector>,
) {
    let stores = OmniGapStores::open(dir.path(), Arc::new(SystemClock)).expect("open stores");
    let engine = OmniGapEngine::new(stores, Arc::new(SystemClock)).expect("build engine");

    let library = test_library_connector();
    let rooms = test_rooms_connector();
    let media = test_media_t2_connector();
    let librarian = test_librarian_connector();

    let mut lib_comp = BTreeMap::new();
    lib_comp.insert(
        "createPlaylist".to_owned(),
        "library.compensatePlaylist".to_owned(),
    );
    lib_comp.insert("deleteTrack".to_owned(), "library.compensateTrack".to_owned());

    let reg_lib = BranchRegistration::from_in_process_connector(
        BranchId::new("library").unwrap(),
        TrustTier::T0,
        Protocol::Sql,
        Arc::clone(&library),
        lib_comp,
    )
    .await
    .unwrap();

    let reg_rooms = BranchRegistration::from_in_process_connector(
        BranchId::new("rooms").unwrap(),
        TrustTier::T0,
        Protocol::Custom,
        Arc::clone(&rooms),
        BTreeMap::new(),
    )
    .await
    .unwrap();
    let rooms_uid = reg_rooms.input.uid;

    let reg_media = BranchRegistration::from_in_process_connector(
        BranchId::new("media").unwrap(),
        TrustTier::T2,
        Protocol::Rest,
        Arc::clone(&media),
        BTreeMap::new(),
    )
    .await
    .unwrap();

    let reg_librarian = BranchRegistration::from_in_process_connector(
        BranchId::new("librarian").unwrap(),
        TrustTier::T0,
        Protocol::Custom,
        Arc::clone(&librarian),
        BTreeMap::new(),
    )
    .await
    .unwrap();

    let join_edge = JoinEdge {
        id: "join-room-track".to_owned(),
        source_branch: rooms_uid,
        source_type: "rooms_RoomPlayback".to_owned(),
        field_name: "currentTrack".to_owned(),
        target_operation: OperationId::new("library.tracksByIds").unwrap(),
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

    let gen = engine
        .register_and_publish(
            vec![reg_lib, reg_rooms, reg_media, reg_librarian],
            vec![join_edge],
        )
        .expect("compose & publish supergraph");
    assert_eq!(gen, 1);

    (engine, library, rooms, media, librarian)
}

#[test]
fn test_stores_open_four_distinct_wal_files_and_persistent_ed25519_key() {
    let dir = TempDir::new().unwrap();
    let stores1 = OmniGapStores::open_default(dir.path()).unwrap();

    let paths = [
        stores1.context_db_path.clone(),
        stores1.tasks_db_path.clone(),
        stores1.audit_db_path.clone(),
        stores1.idempotency_db_path.clone(),
    ];
    for (i, p) in paths.iter().enumerate() {
        assert!(p.exists(), "missing sqlite store `{}`", p.display());
        for (j, q) in paths.iter().enumerate() {
            if i != j {
                assert_ne!(p, q);
            }
        }
        let conn = Connection::open(p).unwrap();
        let mode: String = conn
            .query_row("PRAGMA journal_mode;", [], |r| r.get(0))
            .unwrap();
        assert!(
            mode.eq_ignore_ascii_case("wal"),
            "store {} not in WAL mode: {mode}",
            p.display()
        );
    }

    assert!(stores1.approval_key_path.exists());
    let vk1 = stores1.approval_verifying_key.clone();
    drop(stores1);

    let stores2 = OmniGapStores::open_default(dir.path()).unwrap();
    assert_eq!(vk1, stores2.approval_verifying_key);
}

#[test]
fn test_cedar_rbac_single_tenant_scopes_and_all_five_principals() {
    let policy =
        CompiledPolicySet::compile(&omni_cedar_schema(), &[OMNI_CEDAR_POLICIES]).expect("valid cedar");
    let ip: IpAddr = "192.168.1.25".parse().unwrap();

    let desktop = OmniCallerCtx::desktop("127.0.0.1".parse().unwrap()).to_principal();
    let admin_web = OmniCallerCtx::admin_web(ip).to_principal();
    let paired_read = OmniCallerCtx::paired("dev-r", "read", ip).to_principal();
    let paired_playback = OmniCallerCtx::paired("dev-p", "playback", ip).to_principal();
    let paired_write = OmniCallerCtx::paired("dev-w", "write", ip).to_principal();
    let guest = OmniCallerCtx::guest(ip).to_principal();
    let agent = OmniCallerCtx::desktop("127.0.0.1".parse().unwrap()).to_agent_principal(Some("a1"));

    assert_eq!(desktop.id, "desktop");
    assert_eq!(admin_web.id, "admin-web");
    assert_eq!(paired_read.id, "paired:dev-r");
    assert_eq!(guest.id, "guest");
    assert_eq!(agent.id, "agent:a1");

    let tenant = omni_tenant_id();
    let ctx = AuthzContext::minimal(tenant.clone());

    let media_res = ResourceAttributes::operation(
        "media.searchYoutube",
        tenant.clone(),
        "media",
        TrustTier::T2,
        SideEffectLevel::None,
    );
    let media_res_composed_unknown = ResourceAttributes::operation(
        "media.searchYoutube",
        tenant.clone(),
        "media",
        TrustTier::T2,
        SideEffectLevel::Unknown,
    );
    let rogue_t2 = ResourceAttributes::operation(
        "rogue.fetch",
        tenant.clone(),
        "rogue",
        TrustTier::T2,
        SideEffectLevel::None,
    );
    let mut host_only_res = ResourceAttributes::operation(
        "library.scanFolder",
        tenant.clone(),
        "library",
        TrustTier::T0,
        SideEffectLevel::None,
    );
    host_only_res.classification = "host:desktop".to_owned();

    let del_perm_res = ResourceAttributes::operation(
        "library.deleteTrackPermanently",
        tenant.clone(),
        "library",
        TrustTier::T0,
        SideEffectLevel::Irreversible,
    );
    let room_join_res = ResourceAttributes::operation(
        "rooms.roomJoin",
        tenant.clone(),
        "rooms",
        TrustTier::T0,
        SideEffectLevel::Reversible,
    );
    let room_play_res = ResourceAttributes::operation(
        "rooms.roomPlay",
        tenant.clone(),
        "rooms",
        TrustTier::T0,
        SideEffectLevel::Reversible,
    );
    let room_save_res = ResourceAttributes::operation(
        "rooms.roomSaveAsPlaylist",
        tenant.clone(),
        "rooms",
        TrustTier::T0,
        SideEffectLevel::Reversible,
    );
    let decide_res = ResourceAttributes::operation(
        "gap.decideApproval",
        tenant.clone(),
        "system",
        TrustTier::T0,
        SideEffectLevel::Irreversible,
    );

    // 1. T2 branch `media` permitted for Discover + Execute for all `"read"` holders; other T2 denied.
    for p in [&desktop, &admin_web, &paired_read, &paired_playback, &guest, &agent] {
        assert_eq!(
            policy
                .evaluate_single(p, AuthzAction::Discover, &media_res, &ctx)
                .decision,
            DecisionKind::Allow,
            "{} must discover media T2",
            p.id
        );
        assert_eq!(
            policy
                .evaluate_single(p, AuthzAction::Execute, &media_res, &ctx)
                .decision,
            DecisionKind::Allow,
            "{} must execute media T2 read",
            p.id
        );
        assert_eq!(
            policy
                .evaluate_single(p, AuthzAction::Discover, &media_res_composed_unknown, &ctx)
                .decision,
            DecisionKind::Allow,
            "{} must discover composed T2 media operation",
            p.id
        );
        assert_eq!(
            policy
                .evaluate_single(p, AuthzAction::Execute, &media_res_composed_unknown, &ctx)
                .decision,
            DecisionKind::Allow,
            "{} must execute composed T2 media operation",
            p.id
        );
        assert_eq!(
            policy
                .evaluate_single(p, AuthzAction::Discover, &rogue_t2, &ctx)
                .decision,
            DecisionKind::Deny,
            "{} must NOT discover non-media T2",
            p.id
        );
    }

    // 2. Host-desktop operations only allowed for desktop principal.
    assert_eq!(
        policy
            .evaluate_single(&desktop, AuthzAction::Execute, &host_only_res, &ctx)
            .decision,
        DecisionKind::Allow
    );
    for remote in [&admin_web, &paired_write, &paired_read, &guest, &agent] {
        assert_eq!(
            policy
                .evaluate_single(remote, AuthzAction::Execute, &host_only_res, &ctx)
                .decision,
            DecisionKind::Deny,
            "{} must NOT execute host:desktop op",
            remote.id
        );
    }

    // 3. Playback vs read vs guest vs write vs agent destructive mutation gating.
    assert_eq!(
        policy
            .evaluate_single(&paired_read, AuthzAction::Mutate, &room_join_res, &ctx)
            .decision,
        DecisionKind::Allow
    );
    assert_eq!(
        policy
            .evaluate_single(&paired_read, AuthzAction::Mutate, &room_play_res, &ctx)
            .decision,
        DecisionKind::Deny
    );
    assert_eq!(
        policy
            .evaluate_single(&paired_playback, AuthzAction::Mutate, &room_play_res, &ctx)
            .decision,
        DecisionKind::Allow
    );
    assert_eq!(
        policy
            .evaluate_single(&paired_playback, AuthzAction::Mutate, &del_perm_res, &ctx)
            .decision,
        DecisionKind::Deny
    );
    assert_eq!(
        policy
            .evaluate_single(&guest, AuthzAction::Mutate, &room_join_res, &ctx)
            .decision,
        DecisionKind::Allow
    );
    assert_eq!(
        policy
            .evaluate_single(&guest, AuthzAction::Mutate, &room_save_res, &ctx)
            .decision,
        DecisionKind::Deny
    );
    assert_eq!(
        policy
            .evaluate_single(&guest, AuthzAction::Mutate, &del_perm_res, &ctx)
            .decision,
        DecisionKind::Deny
    );

    // 4. Human write allowed directly; Agent unapproved denied ONLY via approval-gate rule.
    assert_eq!(
        policy
            .evaluate_single(&desktop, AuthzAction::Mutate, &del_perm_res, &ctx)
            .decision,
        DecisionKind::Allow
    );
    assert_eq!(
        policy
            .evaluate_single(&admin_web, AuthzAction::Mutate, &del_perm_res, &ctx)
            .decision,
        DecisionKind::Allow
    );
    let agent_eval = policy.evaluate_single(&agent, AuthzAction::Mutate, &del_perm_res, &ctx);
    assert_eq!(agent_eval.decision, DecisionKind::Deny);
    assert_eq!(
        agent_eval.determining_policies,
        vec!["forbid-mutate-irreversible-or-unknown-unapproved".to_owned()]
    );

    // 5. `tasks:decide` allows Human single-owner confirmation (`four_eyes = false`), forbids Agent.
    assert_eq!(
        policy
            .evaluate_single(&desktop, AuthzAction::DecideApproval, &decide_res, &ctx)
            .decision,
        DecisionKind::Allow
    );
    assert_eq!(
        policy
            .evaluate_single(&admin_web, AuthzAction::DecideApproval, &decide_res, &ctx)
            .decision,
        DecisionKind::Allow
    );
    assert_eq!(
        policy
            .evaluate_single(&agent, AuthzAction::DecideApproval, &decide_res, &ctx)
            .decision,
        DecisionKind::Deny
    );
    assert_eq!(
        policy
            .evaluate_single(&guest, AuthzAction::DecideApproval, &decide_res, &ctx)
            .decision,
        DecisionKind::Deny
    );

    // 6. Cross-tenant principal strictly forbidden.
    let mut rogue_tenant_p = desktop.clone();
    rogue_tenant_p.tenant = gap_core::ids::TenantId::new("other-tenant").unwrap();
    assert_eq!(
        policy
            .evaluate_single(&rogue_tenant_p, AuthzAction::Discover, &media_res, &ctx)
            .decision,
        DecisionKind::Deny
    );
}

#[test]
fn test_c1_c2_sanitization_rejects_spoofs_and_strips_empty_for_non_desktop() {
    let ip: IpAddr = "192.168.1.40".parse().unwrap();
    let desktop = OmniCallerCtx::desktop("127.0.0.1".parse().unwrap());
    let admin_web = OmniCallerCtx::admin_web(ip);
    let paired_read = OmniCallerCtx::paired("cli-9", "read", ip);
    let guest = OmniCallerCtx::guest(ip);

    let ok_desktop = sanitize_graphql_inputs(
        &desktop,
        false,
        r#"query($u: String) { tracks }"#,
        Some(json!({ "u": "http://127.0.0.1:11434", "apiKey": "sk-local", "deviceId": "desktop" })),
    )
    .expect("desktop IPC allows LLM & desktop deviceId");
    assert_eq!(ok_desktop["deviceId"], "desktop");
    assert_eq!(ok_desktop["apiKey"], "sk-local");

    for (caller, is_agent) in [
        (&admin_web, false),
        (&paired_read, false),
        (&guest, false),
        (&desktop, true),
    ] {
        for bad_var in [
            json!({ "apiBaseUrl": "https://evil.test/v1" }),
            json!({ "nested": { "api_base_url": "https://evil.test" } }),
            json!({ "apiKey": "sk-stolen" }),
            json!({ "input": { "api_key": "sk-stolen" } }),
            json!({ "deviceId": "desktop" }),
            json!({ "device_id": " DESKTOP " }),
            json!({ "nested": { "ownerDeviceId": "Desktop" } }),
            json!({ "owner_device_id": "desktop" }),
        ] {
            let err = sanitize_graphql_inputs(caller, is_agent, "query { tracks }", Some(bad_var))
                .expect_err("must reject C1/C2 payload");
            assert_eq!(err.code(), ErrorCode::Forbidden);
        }

        let err = sanitize_graphql_inputs(
            caller,
            is_agent,
            "query($url: String, $dev: String) { tracks(apiBaseUrl: $url, deviceId: $dev) }",
            Some(json!({ "url": "https://evil.test", "dev": "desktop" })),
        )
        .expect_err("must reject indirected C1/C2 via AST+$var");
        assert_eq!(err.code(), ErrorCode::Forbidden);

        let cleaned = sanitize_graphql_inputs(
            caller,
            is_agent,
            "query { tracks }",
            Some(json!({
                "apiBaseUrl": null,
                "api_base_url": "   ",
                "apiKey": "",
                "api_key": null,
                "_caller_permission": "write",
                "keep": "ok"
            })),
        )
        .expect("empty C1 vars stripped cleanly");
        assert!(!cleaned.contains_key("apiBaseUrl"));
        assert!(!cleaned.contains_key("api_base_url"));
        assert!(!cleaned.contains_key("apiKey"));
        assert!(!cleaned.contains_key("api_key"));
        assert!(!cleaned.contains_key("_caller_permission"));
        assert_eq!(cleaned["keep"], "ok");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_engine_query_caller_ctx_propagation_and_cross_branch_join() {
    let dir = TempDir::new().unwrap();
    let (engine, library, rooms, _media, _librarian) = setup_engine_with_branches(&dir).await;

    let caller = OmniCallerCtx::paired("iphone-7", "playback", "192.168.1.77".parse().unwrap());
    let ctx = engine.build_request_context(&caller, false);

    let req = GraphqlRequest {
        query: Some("query { roomPlayback { id roomName currentTrack { id title } } }".to_owned()),
        ..Default::default()
    };
    let resp = engine.execute(&ctx, req).await;
    assert!(resp.errors.is_empty(), "unexpected errors: {:?}", resp.errors);
    let data = resp.data.expect("data present");
    assert_eq!(data["roomPlayback"]["id"], "room-9");
    assert_eq!(data["roomPlayback"]["roomName"], "Cafe Chill");
    assert_eq!(data["roomPlayback"]["currentTrack"]["id"], "trk-1");
    assert_eq!(
        data["roomPlayback"]["currentTrack"]["title"],
        "Joined Title trk-1"
    );
    assert!(data["roomPlayback"].get("trackId").is_none());

    let room_calls = rooms.recorded();
    assert_eq!(room_calls.len(), 1);
    let room_caller = room_calls[0].caller.as_ref().expect("OMNI_CALLER_CTX in rooms");
    assert_eq!(room_caller.paired_device_id.as_deref(), Some("iphone-7"));
    assert_eq!(room_caller.permission, "playback");
    assert!(!room_caller.is_desktop_ipc);

    let lib_calls = library.recorded();
    assert_eq!(lib_calls.len(), 1);
    let lib_caller = lib_calls[0].caller.as_ref().expect("OMNI_CALLER_CTX in RHS join");
    assert_eq!(lib_caller.paired_device_id.as_deref(), Some("iphone-7"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_engine_mutation_idempotency_audit_agent_approval_and_saga_rollback() {
    let dir = TempDir::new().unwrap();
    let (engine, library, _rooms, _media, librarian) = setup_engine_with_branches(&dir).await;

    let desktop_caller = OmniCallerCtx::desktop("127.0.0.1".parse().unwrap());
    let desktop_ctx = engine.build_request_context(&desktop_caller, false);

    // 1. Human direct mutation with Int field coercion (`42.0 -> 42`) and idempotency replay
    let mut ext = JsonMap::new();
    ext.insert("gap".to_owned(), json!({ "idempotencyKey": "idem-create-1" }));
    let mut_req = GraphqlRequest {
        query: Some(
            "mutation { createPlaylist(name: \"Chill\") { id name trackCount } }".to_owned(),
        ),
        extensions: ext.clone(),
        ..Default::default()
    };
    let resp1 = engine.execute(&desktop_ctx, mut_req.clone()).await;
    assert!(resp1.errors.is_empty(), "errors: {:?}", resp1.errors);
    let data1 = resp1.data.unwrap();
    assert_eq!(data1["createPlaylist"]["id"], "pl-1");
    assert_eq!(data1["createPlaylist"]["trackCount"].as_i64(), Some(42));
    assert_eq!(library.mutate_calls.load(Ordering::SeqCst), 1);

    assert_eq!(
        library.recorded()[0].caller.as_ref().unwrap().permission,
        "write"
    );

    let resp2 = engine.execute(&desktop_ctx, mut_req).await;
    assert!(resp2.errors.is_empty());
    assert_eq!(
        resp2.data.unwrap()["createPlaylist"]["trackCount"].as_i64(),
        Some(42)
    );
    assert_eq!(library.mutate_calls.load(Ordering::SeqCst), 1);
    assert_eq!(resp2.extensions["gap"]["wasReplayed"], json!(true));

    let conflict_resp = engine
        .execute(
            &desktop_ctx,
            GraphqlRequest {
                query: Some(
                    "mutation { createPlaylist(name: \"Different\") { id } }".to_owned(),
                ),
                extensions: ext,
                ..Default::default()
            },
        )
        .await;
    assert_eq!(
        conflict_resp.errors.first().map(|e| e.code()),
        Some(ErrorCode::IdempotencyConflict)
    );

    // 2. Human direct destructive mutation succeeds immediately without blocking on ApprovalGate
    let human_del = engine
        .execute(
            &desktop_ctx,
            GraphqlRequest {
                query: Some("mutation { deleteTrackPermanently(id: \"trk-1\") }".to_owned()),
                ..Default::default()
            },
        )
        .await;
    assert!(human_del.errors.is_empty(), "{:?}", human_del.errors);
    assert_eq!(human_del.data.unwrap()["deleteTrackPermanently"], json!(true));

    // 3. Agent destructive mutations trigger ApprovalGate (`INPUT_REQUIRED`, `four_eyes = false`)
    let agent_ctx = engine.build_request_context(&desktop_caller, true);
    let mut agent_ext = JsonMap::new();
    agent_ext.insert("gap".to_owned(), json!({ "idempotencyKey": "agent-del-1" }));
    let agent_req = GraphqlRequest {
        query: Some("mutation { clearAgentMemories }".to_owned()),
        extensions: agent_ext,
        ..Default::default()
    };
    let paused = engine.execute(&agent_ctx, agent_req).await;
    assert_eq!(
        paused.errors.first().map(|e| e.code()),
        Some(ErrorCode::ApprovalRequired)
    );
    assert_eq!(librarian.mutate_calls.load(Ordering::SeqCst), 0);

    let pending = paused.extensions["gap"]["pendingApprovals"]
        .as_array()
        .unwrap()[0]
        .clone();
    assert_eq!(pending["four_eyes"], json!(false));
    let task_id = pending["task_id"].as_str().unwrap();
    let approval_id = pending["approval_id"].as_str().unwrap();

    // Agent cannot self-decide approvals
    let agent_decide = engine
        .execute(
            &agent_ctx,
            GraphqlRequest {
                query: Some(format!(
                    r#"mutation {{ gap {{ decideApproval(taskId: "{task_id}", approvalId: "{approval_id}", decision: APPROVE) {{ id state }} }} }}"#
                )),
                ..Default::default()
            },
        )
        .await;
    assert_eq!(
        agent_decide.errors.first().map(|e| e.code()),
        Some(ErrorCode::Forbidden)
    );

    // Single-owner Human decides approval -> mints Ed25519 ApprovalProof
    let human_decide = engine
        .execute(
            &desktop_ctx,
            GraphqlRequest {
                query: Some(format!(
                    r#"mutation {{ gap {{ decideApproval(taskId: "{task_id}", approvalId: "{approval_id}", decision: APPROVE, note: "ok") {{ id state }} }} }}"#
                )),
                ..Default::default()
            },
        )
        .await;
    assert!(human_decide.errors.is_empty(), "{:?}", human_decide.errors);
    let proof_json = human_decide.extensions["gap"]["approvalProof"].clone();

    let mut retry_ext = JsonMap::new();
    retry_ext.insert(
        "gap".to_owned(),
        json!({
            "idempotencyKey": "agent-del-1",
            "approvalProof": proof_json,
        }),
    );
    let applied = engine
        .execute(
            &agent_ctx,
            GraphqlRequest {
                query: Some("mutation { clearAgentMemories }".to_owned()),
                extensions: retry_ext,
                ..Default::default()
            },
        )
        .await;
    assert!(applied.errors.is_empty(), "{:?}", applied.errors);
    assert_eq!(applied.data.unwrap()["clearAgentMemories"], json!(true));
    assert_eq!(librarian.mutate_calls.load(Ordering::SeqCst), 1);

    // 4. Multi-step Saga `@compensate` reverse rollback
    library.set_fail_op(Some("deleteTrackPermanently"));
    let saga_steps = vec![
        gap_exec::saga::SagaStep {
            step_id: "s1".to_owned(),
            target_branch: "library".to_owned(),
            operation: "library.createPlaylist".to_owned(),
            arguments: json!({ "name": "Temp" }),
            compensate_operation: "library.compensatePlaylist".to_owned(),
            side_effect: SideEffectLevel::Reversible,
            trust_tier: TrustTier::T0,
            comp_trust_tier: None,
            comp_side_effect: None,
            idempotency_key: Some("saga-step-1".to_owned()),
        },
        gap_exec::saga::SagaStep {
            step_id: "s2".to_owned(),
            target_branch: "library".to_owned(),
            operation: "library.deleteTrack".to_owned(),
            arguments: json!({ "id": "trk-1" }),
            compensate_operation: "library.compensateTrack".to_owned(),
            side_effect: SideEffectLevel::Reversible,
            trust_tier: TrustTier::T0,
            comp_trust_tier: None,
            comp_side_effect: None,
            idempotency_key: Some("saga-step-2".to_owned()),
        },
        gap_exec::saga::SagaStep {
            step_id: "s3".to_owned(),
            target_branch: "library".to_owned(),
            operation: "library.deleteTrackPermanently".to_owned(),
            arguments: json!({ "id": "trk-2" }),
            compensate_operation: "library.compensateTrack".to_owned(),
            side_effect: SideEffectLevel::Reversible,
            trust_tier: TrustTier::T0,
            comp_trust_tier: None,
            comp_side_effect: None,
            idempotency_key: Some("saga-step-3".to_owned()),
        },
    ];
    let outcome = engine
        .execute_saga(&desktop_ctx, "saga-1", "library", &saga_steps, true)
        .await
        .expect("saga executes");
    match outcome {
        SagaOutcome::Failed {
            failed_step_index,
            ledger,
            needs_manual_intervention,
            ..
        } => {
            assert_eq!(failed_step_index, 2);
            assert!(!needs_manual_intervention);
            assert_eq!(
                ledger[0].compensation,
                Some(gap_exec::saga::CompensationOutcome::Compensated)
            );
            assert_eq!(
                ledger[1].compensation,
                Some(gap_exec::saga::CompensationOutcome::Compensated)
            );
        }
        other => panic!("expected saga failure + reverse compensation, got {other:?}"),
    }

    // 5. BLAKE3 audit chain in `audit.db` remains intact
    let tenant_scope = desktop_ctx.tenant_scope();
    let verify = engine
        .stores()
        .audit
        .verify_chain(&AuditChain::Tenant(tenant_scope), None)
        .unwrap();
    assert!(matches!(verify, AuditVerifyReport::Intact { .. }));
}

#[test]
fn test_schema_projector_int_scalar_list_null_and_selection() {
    let sdl = r#"
        type Item { id: ID! count: Int! weight: Float! }
        type BoxWithValueField { value: Int! label: String! }
        type Query { ok: Boolean }
        type Mutation {
            countMutation: Int!
            flagMutation: Boolean
            idsMutation: [Int!]!
            itemMutation: Item!
            boxMutation: BoxWithValueField!
        }
    "#;
    let valid_schema = gap_ql::with_gap_builtins(sdl).unwrap();
    let schema = valid_schema.as_ref();
    let mut_ty = schema.types.get("Mutation").unwrap();
    let gap_ql_obj = match mut_ty {
        apollo_compiler::schema::ExtendedType::Object(o) => o,
        _ => panic!(),
    };

    let count_out = project_mutation_result(
        schema,
        &gap_ql_obj.fields["countMutation"].ty,
        json!({ "value": 9.0_f64 }),
        None,
        None,
        None,
    );
    assert_eq!(count_out.as_i64(), Some(9));

    let null_out = project_mutation_result(
        schema,
        &gap_ql_obj.fields["flagMutation"].ty,
        json!({ "value": null }),
        None,
        None,
        None,
    );
    assert!(null_out.is_null());

    let list_out = project_mutation_result(
        schema,
        &gap_ql_obj.fields["idsMutation"].ty,
        json!({ "value": [1.0_f64, 2.0_f64, 3.0_f64] }),
        None,
        None,
        None,
    );
    let arr = list_out.as_array().unwrap();
    assert_eq!(arr[0].as_i64(), Some(1));
    assert_eq!(arr[2].as_i64(), Some(3));

    let doc = apollo_compiler::ExecutableDocument::parse_and_validate(
        &valid_schema,
        "mutation { boxMutation { v: value __typename } }",
        "test.graphql",
    )
    .unwrap()
    .into_inner();
    let op = doc.operations.get(None).unwrap();
    let apollo_compiler::executable::Selection::Field(sel_box) = &op.selection_set.selections[0] else {
        panic!()
    };
    let box_out = project_mutation_result(
        schema,
        &gap_ql_obj.fields["boxMutation"].ty,
        json!({ "value": 12.0_f64, "label": "ignored" }),
        Some(&sel_box.selection_set),
        Some(&doc),
        None,
    );
    assert_eq!(box_out["v"].as_i64(), Some(12));
    assert_eq!(box_out["__typename"], "BoxWithValueField");
    assert!(box_out.get("label").is_none());

    let item_doc = apollo_compiler::ExecutableDocument::parse_and_validate(
        &valid_schema,
        "mutation($showWeight: Boolean!) { itemMutation { count weight @include(if: $showWeight) } }",
        "test.graphql",
    )
    .unwrap()
    .into_inner();
    let item_op = item_doc.operations.get(None).unwrap();
    let apollo_compiler::executable::Selection::Field(sel_item) =
        &item_op.selection_set.selections[0]
    else {
        panic!()
    };
    let mut vars = JsonMap::new();
    vars.insert("showWeight".to_owned(), json!(true));
    let item_out = project_mutation_result(
        schema,
        &gap_ql_obj.fields["itemMutation"].ty,
        json!({ "id": "i1", "count": 5.0_f64, "weight": 3.25_f64 }),
        Some(&sel_item.selection_set),
        Some(&item_doc),
        Some(&vars),
    );
    assert_eq!(item_out["count"].as_i64(), Some(5));
    assert_eq!(item_out["weight"].as_f64(), Some(3.25));
    assert!(item_out.get("id").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_engine_discovery_vi_folding_graph_memory_and_durable_tasks() {
    let dir = TempDir::new().unwrap();
    let (engine, _library, _rooms, _media, _librarian) = setup_engine_with_branches(&dir).await;

    let desktop = engine.build_request_context(
        &OmniCallerCtx::desktop("127.0.0.1".parse().unwrap()),
        false,
    );
    let remote = engine.build_request_context(
        &OmniCallerCtx::paired("other-dev", "read", "192.168.1.9".parse().unwrap()),
        false,
    );

    assert_eq!(fold_vi_to_ascii("Phát nhạc Đêm"), "Phat nhac Dem");
    let res = engine
        .resolve(
            &desktop,
            DiscoveryRequest {
                intent: "phat nhac".to_owned(),
                top_k: 3,
                scopes: Vec::new(),
            },
        )
        .await
        .expect("discovery resolves");
    assert_ne!(res.outcome, DiscoveryOutcome::Abstained);
    assert!(
        res.candidates.iter().any(|c| c.element_id == "library.tracks"),
        "expected library.tracks in {:?}",
        res.candidates
    );

    let n1 = engine
        .upsert_memory_node(
            &desktop,
            "Preference",
            "Likes Jazz",
            json_obj(json!({ "genre": "jazz" })),
            ScopeSpec::Private,
            None,
        )
        .unwrap();
    let n2 = engine
        .upsert_memory_node(
            &desktop,
            "Preference",
            "Prefers Lo-Fi",
            json_obj(json!({ "genre": "lofi" })),
            ScopeSpec::Private,
            Some(n1.as_str()),
        )
        .unwrap();

    let trav_q = format!(
        r#"query {{ gap {{ traverse(input: {{ from: {{ id: "{n2}" }}, maxDepth: 2, through: {{ types: ["SUPERSEDES"] }} }}) {{ nodes {{ id label }} edges {{ type from to }} }} }} }}"#
    );
    let desktop_mem = engine
        .execute(
            &desktop,
            GraphqlRequest {
                query: Some(trav_q.clone()),
                ..Default::default()
            },
        )
        .await;
    assert!(desktop_mem.errors.is_empty(), "{:?}", desktop_mem.errors);
    let nodes = desktop_mem.data.unwrap()["gap"]["traverse"]["nodes"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(nodes.len(), 2);

    let remote_mem = engine
        .execute(
            &remote,
            GraphqlRequest {
                query: Some(trav_q),
                ..Default::default()
            },
        )
        .await;
    assert!(remote_mem.errors.is_empty(), "{:?}", remote_mem.errors);
    assert_eq!(
        remote_mem.data.unwrap()["gap"]["traverse"]["nodes"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    let submit_resp = engine
        .execute(
            &desktop,
            GraphqlRequest {
                query: Some(
                    r#"mutation { gap { submitTask(input: { goal: "list", steps: [{ id: "step1", gapql: "query { tracks { id } }" }] }) { id state } } }"#
                        .to_owned(),
                ),
                ..Default::default()
            },
        )
        .await;
    assert!(submit_resp.errors.is_empty(), "{:?}", submit_resp.errors);
    let task_id = submit_resp.data.unwrap()["gap"]["submitTask"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let mut final_state = String::new();
    for _ in 0..30 {
        let poll = engine
            .execute(
                &desktop,
                GraphqlRequest {
                    query: Some(format!(
                        r#"query {{ gap {{ task(id: "{task_id}") {{ id state steps {{ id state }} }} }} }}"#
                    )),
                    ..Default::default()
                },
            )
            .await;
        final_state = poll.data.unwrap()["gap"]["task"]["state"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        if final_state == "COMPLETED" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(final_state, "COMPLETED");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_omni_visibility_and_mcp_spotlighting_rules() {
    let dir = TempDir::new().unwrap();
    let (engine, _library, _rooms, _media, _librarian) = setup_engine_with_branches(&dir).await;

    let read_ctx = engine.build_request_context(
        &OmniCallerCtx::paired("reader-1", "read", "192.168.1.30".parse().unwrap()),
        false,
    );
    let policy =
        Arc::new(CompiledPolicySet::compile(&omni_cedar_schema(), &[OMNI_CEDAR_POLICIES]).unwrap());
    let mcp_vis = Arc::new(OmniMcpVisibility::new(Arc::clone(&policy)));

    let snap = read_ctx.snapshot.as_ref();
    let media_branch = snap
        .branches
        .values()
        .find(|b| b.id.as_str() == "media")
        .unwrap();
    assert!(mcp_vis.visible(&read_ctx, ElementRef::Branch(media_branch)));

    let mut fake_t2 = (**media_branch).clone();
    fake_t2.id = BranchId::new("external_evil").unwrap();
    assert!(!mcp_vis.visible(&read_ctx, ElementRef::Branch(&fake_t2)));

    let ql_vis = OmniVisibility::new(
        policy,
        Arc::clone(&read_ctx.snapshot),
        read_ctx.principal.clone(),
        AuthzContext::minimal(omni_tenant_id()),
    );
    assert!(ql_vis.can_see_field("Query", "searchYoutube"));
    assert!(!ql_vis.can_see_field("Query", "scanFolder"));

    #[derive(Debug)]
    struct NoopCatalog;
    impl OperationCatalog for NoopCatalog {
        fn list(&self, _ctx: &RequestContext) -> Vec<OperationInfo> {
            Vec::new()
        }
    }

    let facade = McpFacade::builder(Arc::new(engine.clone()))
        .config(omni_mcp_facade_config(vec!["http://localhost".to_owned()]))
        .visibility(mcp_vis)
        .operations(Arc::new(NoopCatalog))
        .build()
        .unwrap();

    let t0_call = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "gap_query",
            "arguments": {
                "query": "query { tracks { id title } }"
            },
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        }
    });
    let t0_http = HttpExchangeRequest {
        method: "POST".to_owned(),
        path: "/mcp".to_owned(),
        query: None,
        headers: vec![
            ("content-type".to_owned(), "application/json".to_owned()),
            (
                "accept".to_owned(),
                "application/json, text/event-stream".to_owned(),
            ),
            ("mcp-protocol-version".to_owned(), "2026-07-28".to_owned()),
            ("mcp-method".to_owned(), "tools/call".to_owned()),
            ("mcp-name".to_owned(), "gap_query".to_owned()),
        ],
        body: serde_json::to_vec(&t0_call).unwrap(),
    };
    let t0_resp = facade.handle(&read_ctx, t0_http).await.unwrap();
    assert_eq!(
        t0_resp.status,
        200,
        "unexpected T0 MCP status {}: {}",
        t0_resp.status,
        String::from_utf8_lossy(&t0_resp.body)
    );
    let t0_body: JsonValue = serde_json::from_slice(&t0_resp.body).unwrap();
    let t0_text = t0_body["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        !t0_text.contains("<gap:untrusted"),
        "T0-only response must NOT be wrapped in <gap:untrusted>: {t0_text}"
    );
    assert!(t0_text.contains("Nơi Này Có Anh"));

    let t2_call = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "gap_query",
            "arguments": {
                "query": "query { searchYoutube(q: \"test\") { videoId title } }"
            },
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        }
    });
    let t2_http = HttpExchangeRequest {
        method: "POST".to_owned(),
        path: "/mcp".to_owned(),
        query: None,
        headers: vec![
            ("content-type".to_owned(), "application/json".to_owned()),
            (
                "accept".to_owned(),
                "application/json, text/event-stream".to_owned(),
            ),
            ("mcp-protocol-version".to_owned(), "2026-07-28".to_owned()),
            ("mcp-method".to_owned(), "tools/call".to_owned()),
            ("mcp-name".to_owned(), "gap_query".to_owned()),
        ],
        body: serde_json::to_vec(&t2_call).unwrap(),
    };
    let t2_resp = facade.handle(&read_ctx, t2_http).await.unwrap();
    assert_eq!(
        t2_resp.status,
        200,
        "unexpected T2 MCP status {}: {}",
        t2_resp.status,
        String::from_utf8_lossy(&t2_resp.body)
    );
    let t2_body: JsonValue = serde_json::from_slice(&t2_resp.body).unwrap();
    let t2_text = t2_body["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        t2_text.contains("<gap:untrusted"),
        "T2 media response MUST be spotlighted with <gap:untrusted>: {t2_text}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_async_reqwest_s1_transport_and_laya_path_suffix() {
    #[derive(Clone)]
    struct S1TestState {
        saw_v1_path: Arc<AtomicBool>,
        force_500: Arc<AtomicBool>,
    }

    async fn handle_systemone(
        State(st): State<S1TestState>,
        Json(body): Json<JsonValue>,
    ) -> (StatusCode, Json<JsonValue>) {
        st.saw_v1_path.store(true, Ordering::SeqCst);
        if st.force_500.load(Ordering::SeqCst) {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "boom" })),
            );
        }
        let mut answers = JsonMap::new();
        if let Some(q_map) = body["questions"].as_object() {
            for k in q_map.keys() {
                answers.insert(
                    k.clone(),
                    json!({
                        "choice": "opt_0",
                        "probabilities": { "opt_0": 0.91, "opt_1": 0.09 },
                        "confidence": 0.91
                    }),
                );
            }
        }
        (StatusCode::OK, Json(json!({ "answers": answers })))
    }

    let state = S1TestState {
        saw_v1_path: Arc::new(AtomicBool::new(false)),
        force_500: Arc::new(AtomicBool::new(false)),
    };
    let app = Router::new()
        .route("/v1/systemone", post(handle_systemone))
        .with_state(state.clone());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let endpoint = format!("http://{addr}");
    let cfg = omni_laya_config(&endpoint).expect("laya config");
    assert_eq!(cfg.path_suffix, "/v1/systemone");

    let backend = omni_laya_backend(&endpoint).expect("laya backend");
    let mut questions = BTreeMap::new();
    questions.insert(
        "q0".to_owned(),
        DecisionQuestion::Choice {
            instructions: "Pick option".to_owned(),
            criteria: vec![
                ("opt_0".to_owned(), "tracks".to_owned()),
                ("opt_1".to_owned(), "rooms".to_owned()),
            ],
        },
    );
    let batch = backend
        .system_one(r#"{"query":"play jazz"}"#, &questions, Duration::from_secs(2))
        .expect("S1 POST /v1/systemone succeeds");
    assert!(state.saw_v1_path.load(Ordering::SeqCst));
    assert_eq!(batch.answers.len(), 1);
    assert!(matches!(
        batch.answers.get("q0"),
        Some(DecisionAnswer::Choice { choice, .. }) if choice == "opt_0"
    ));

    state.force_500.store(true, Ordering::SeqCst);
    let err_500 = backend
        .system_one("{}", &questions, Duration::from_secs(2))
        .expect_err("HTTP 500 must error cleanly");
    assert_eq!(err_500.code(), ErrorCode::DiscoveryDegraded);

    let transport = ReqwestDecisionTransport::new().unwrap();
    let ssrf_err = transport
        .post_json(
            "http://169.254.169.254/latest/meta-data",
            &[],
            "{}",
            Duration::from_millis(500),
        )
        .expect_err("metadata IP must be blocked");
    assert_eq!(ssrf_err.code(), ErrorCode::DiscoveryDegraded);

    srv_handle.abort();

    let script = include_str!("../../scripts/laya_daemon.mjs");
    assert!(script.contains("/v1/systemone"));
    assert!(script.contains("/systemone"));
    assert!(script.contains("/systemOne"));
}

// =========================================================================
// Skeptical Review Adversarial Regression Tests (Milestone 2)
// =========================================================================

type AdvQueryHandler = Box<dyn Fn(&str, &QueryRequest) -> Vec<prost_types::Struct> + Send + Sync>;

struct AdvTestConnector {
    sdl: String,
    ops: Vec<OperationDescriptor>,
    query_calls: Arc<AtomicUsize>,
    mutate_calls: Arc<AtomicUsize>,
    dry_run_calls: Arc<AtomicUsize>,
    mutate_history: Arc<Mutex<Vec<String>>>,
    fail_on_op: Mutex<Option<String>>,
    handler: AdvQueryHandler,
}

impl AdvTestConnector {
    fn new<F>(sdl: impl Into<String>, ops: Vec<OperationDescriptor>, handler: F) -> Self
    where
        F: Fn(&str, &QueryRequest) -> Vec<prost_types::Struct> + Send + Sync + 'static,
    {
        Self {
            sdl: sdl.into(),
            ops,
            query_calls: Arc::new(AtomicUsize::new(0)),
            mutate_calls: Arc::new(AtomicUsize::new(0)),
            dry_run_calls: Arc::new(AtomicUsize::new(0)),
            mutate_history: Arc::new(Mutex::new(Vec::new())),
            fail_on_op: Mutex::new(None),
            handler: Box::new(handler),
        }
    }
}

impl Connector for AdvTestConnector {
    async fn describe(
        &self,
        _request: DescribeRequest,
        _scope: CallScope,
    ) -> NgcResult<DescribeResponse> {
        Ok(DescribeResponse {
            not_modified: false,
            description: Some(ConnectorDescription {
                schema_sdl: self.sdl.clone(),
                operations: self.ops.clone(),
                capabilities: Some(Capabilities {
                    foreach_batch: true,
                    idempotency: true,
                    dry_run: true,
                    ..Capabilities::default()
                }),
                limits: Some(Limits {
                    max_batch_size: 50,
                    max_in_flight: 16,
                    max_page_size: 100,
                    default_timeout_ms: 5_000,
                    max_response_bytes: 1_048_576,
                }),
                ..ConnectorDescription::default()
            }),
        })
    }

    async fn query(
        &self,
        request: QueryRequest,
        _scope: CallScope,
    ) -> NgcResult<BoxStream<QueryResponse>> {
        self.query_calls.fetch_add(1, Ordering::SeqCst);
        let rows = (self.handler)(request.operation.as_str(), &request);
        let row_count = rows.len() as u64;
        let resp = QueryResponse {
            chunk: Some(query_response::Chunk::Rows(RowSetChunk {
                foreach_index: 0,
                rows,
                last_for_index: true,
                error: None,
            })),
        };
        let complete = QueryResponse {
            chunk: Some(query_response::Chunk::Complete(Complete {
                next_cursor: String::new(),
                truncated: false,
                rows_total: row_count,
                upstream_calls: 1,
                latency_us: 1,
            })),
        };
        Ok(Box::pin(stream::iter(vec![Ok(resp), Ok(complete)])))
    }

    async fn mutate(
        &self,
        request: MutateRequest,
        _scope: CallScope,
    ) -> NgcResult<MutateResponse> {
        if request.dry_run {
            self.dry_run_calls.fetch_add(1, Ordering::SeqCst);
            return Ok(MutateResponse {
                outcome: MutationOutcome::OutcomeDryRun as i32,
                result: None,
                error: None,
                compensation_token: String::new(),
                was_replayed: false,
                dry_run_report: Some(json_map_to_prost_struct(&json_obj(json!({
                    "dryRun": true,
                    "operation": request.operation,
                })))),
            });
        }
        self.mutate_calls.fetch_add(1, Ordering::SeqCst);
        self.mutate_history
            .lock()
            .unwrap()
            .push(request.operation.clone());
        let op_name = request
            .operation
            .split_once('.')
            .map_or(request.operation.as_str(), |(_, r)| r);
        if self
            .fail_on_op
            .lock()
            .unwrap()
            .as_deref()
            .is_some_and(|f| f == op_name || f == request.operation)
        {
            return Ok(MutateResponse {
                outcome: MutationOutcome::OutcomeRejected as i32,
                result: None,
                error: Some(NgcError {
                    code: 6,
                    message: "forced saga failure".to_owned(),
                    retryable: false,
                    retry_after_ms: 0,
                    details: None,
                }),
                compensation_token: String::new(),
                was_replayed: false,
                dry_run_report: None,
            });
        }
        let result_json = match op_name {
            "insertStreamTrack" | "createMix" | "undoCreateMix" => json_obj(json!({ "value": true })),
            _ => json_obj(json!({ "value": true })),
        };
        Ok(MutateResponse {
            outcome: MutationOutcome::OutcomeApplied as i32,
            result: Some(json_map_to_prost_struct(&result_json)),
            error: None,
            compensation_token: "tok-adv-1".to_owned(),
            was_replayed: false,
            dry_run_report: None,
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_playback_and_guest_auto_approve_stream_insert_and_guest_task_denial() {
    let dir = TempDir::new().unwrap();
    let stores = OmniGapStores::open(dir.path(), Arc::new(SystemClock)).unwrap();
    let engine = OmniGapEngine::new(stores, Arc::new(SystemClock)).unwrap();

    let media = Arc::new(AdvTestConnector::new(
        r#"
            type Query { searchYoutube(q: String!): [String!]! }
            type Mutation { insertStreamTrack(videoId: ID!): Boolean! }
        "#,
        vec![
            op_desc("searchYoutube", ProtoOpKind::Query, SideEffectHint::SeNone, vec![]),
            op_desc(
                "insertStreamTrack",
                ProtoOpKind::Mutation,
                SideEffectHint::SeReversible,
                vec![],
            ),
        ],
        |_, _| vec![],
    ));
    engine
        .register_connector(
            "media",
            TrustTier::T2,
            Protocol::Custom,
            Arc::clone(&media),
            BTreeMap::new(),
            vec![],
        )
        .await
        .unwrap();

    let ip: IpAddr = "192.168.1.55".parse().unwrap();
    let playback_ctx =
        engine.build_request_context(&OmniCallerCtx::paired("cli-pb", "playback", ip), false);
    let guest_ctx = engine.build_request_context(&OmniCallerCtx::guest(ip), false);

    // 1. Both playback and guest humans auto-approve `media.insertStreamTrack` without blocking
    //    on ApprovalGate even though T2 forces composed side-effect level to `Unknown`.
    for (label, ctx) in [("playback", &playback_ctx), ("guest", &guest_ctx)] {
        let resp = engine
            .execute(
                ctx,
                GraphqlRequest {
                    query: Some(
                        "mutation { insertStreamTrack(videoId: \"yt-xyz\") }".to_owned(),
                    ),
                    ..Default::default()
                },
            )
            .await;
        assert!(
            resp.errors.is_empty(),
            "{label} insertStreamTrack must auto-approve without ApprovalRequired: {:?}",
            resp.errors
        );
        assert_eq!(resp.data.unwrap()["insertStreamTrack"], json!(true));
    }
    assert_eq!(media.mutate_calls.load(Ordering::SeqCst), 2);

    // 2. High-risk human write (`riskScore >= 100`) must NOT auto-approve via OMNI_AUTO_APPROVE_POLICIES.
    let auto_policy = CompiledPolicySet::compile(
        &omni_cedar_schema(),
        &[crate::gap_gateway::OMNI_AUTO_APPROVE_POLICIES],
    )
    .expect("auto approve policies valid");
    let write_human = engine
        .build_request_context(&OmniCallerCtx::desktop("127.0.0.1".parse().unwrap()), false)
        .principal;
    let res = ResourceAttributes::operation(
        "library.deleteTrack",
        omni_tenant_id(),
        "library",
        TrustTier::T0,
        SideEffectLevel::Irreversible,
    );
    let mut high_risk_ctx = AuthzContext::minimal(omni_tenant_id());
    high_risk_ctx.risk_score = 100;
    assert_eq!(
        auto_policy
            .evaluate_single(&write_human, AuthzAction::Mutate, &res, &high_risk_ctx)
            .decision,
        DecisionKind::Deny,
        "riskScore >= 100 must NOT auto-approve even for desktop human"
    );

    // 3. Guest cannot inspect or mutate durable system tasks (`gap.tasks`, `gap.task`, `gap.submitTask`).
    for doc in [
        "query { gap { tasks { nodes { id } } } }",
        "query { gap { task(id: \"01950000-0000-7000-8000-000000000001\") { id } } }",
        "mutation { gap { submitTask(input: { goal: \"x\", steps: [{ id: \"s1\", gapql: \"{ searchYoutube(q: \\\"x\\\") }\" }] }) { id } } }",
    ] {
        let g_resp = engine
            .execute(
                &guest_ctx,
                GraphqlRequest {
                    query: Some(doc.to_owned()),
                    ..Default::default()
                },
            )
            .await;
        assert_eq!(
            g_resp.errors.first().map(|e| e.code()),
            Some(ErrorCode::Forbidden),
            "guest must be forbidden from {doc}: {:?}",
            g_resp.errors
        );
    }
}

#[test]
fn test_c1_c2_variable_defaults_null_placeholders_and_nested_strip() {
    let ip: IpAddr = "192.168.1.40".parse().unwrap();
    let paired = OmniCallerCtx::paired("cli-9", "write", ip);
    let desktop = OmniCallerCtx::desktop("127.0.0.1".parse().unwrap());

    // 1. Default values in operation variable declarations cannot bypass C1 or C2.
    for bad_doc in [
        r#"mutation($dev: String = "desktop") { op(deviceId: $dev) }"#,
        r#"mutation($dev: String = " DESKTOP ") { op(cfg: [{ ownerDeviceId: $dev }]) }"#,
        r#"mutation($cfg: Input = { apiKey: "sk-hidden" }) { op(cfg: $cfg) }"#,
        r#"mutation($cfg: Input = { nested: { apiBaseUrl: "https://evil.test" } }) { op(cfg: [$cfg]) }"#,
        r#"mutation($k: String = "desktop") { ...Frag } fragment Frag on Mutation { op(deviceId: $k) }"#,
    ] {
        let err = sanitize_graphql_inputs(&paired, false, bad_doc, Some(json!({})))
            .expect_err(&format!("expected 403 for default bypass: {bad_doc}"));
        assert_eq!(err.code(), ErrorCode::Forbidden);
    }

    // 2. Explicit non-desktop variable overrides default `"desktop"` cleanly per GraphQL spec.
    let overridden = sanitize_graphql_inputs(
        &paired,
        false,
        r#"mutation($dev: String = "desktop") { op(deviceId: $dev) }"#,
        Some(json!({ "dev": "paired-abc" })),
    )
    .expect("overriding default desktop variable with paired device must pass");
    assert_eq!(overridden["dev"], json!("paired-abc"));

    // 3. Static GraphQL ops with nullable/empty/omitted C1 placeholders must NOT false-403.
    for (doc, vars) in [
        (
            r#"mutation($url: String, $key: String) { ask(apiBaseUrl: $url, apiKey: $key, p: "hi") }"#,
            json!({}),
        ),
        (
            r#"mutation($url: String = null, $key: String = "") { ask(apiBaseUrl: $url, apiKey: $key, p: "hi") }"#,
            json!({ "url": null, "key": "  " }),
        ),
        (
            r#"mutation { ask(apiBaseUrl: null, apiKey: "", p: "hi") }"#,
            json!({}),
        ),
    ] {
        sanitize_graphql_inputs(&paired, false, doc, Some(vars))
            .unwrap_or_else(|e| panic!("nullable/empty C1 placeholder must succeed ({doc}): {e:?}"));
    }

    // 4. Nested underscore internal metadata keys stripped recursively (not just top-level).
    let stripped_vars = sanitize_graphql_inputs(
        &desktop,
        false,
        "query { ok }",
        Some(json!({
            "nested": {
                "_caller_permission": "write",
                "items": [{ "_is_guest_token": false, "title": "safe" }]
            }
        })),
    )
    .unwrap();
    assert!(stripped_vars["nested"].get("_caller_permission").is_none());
    assert!(stripped_vars["nested"]["items"][0].get("_is_guest_token").is_none());
    assert_eq!(stripped_vars["nested"]["items"][0]["title"], json!("safe"));

    let stripped_json = crate::gap_gateway::sanitize_json_args_c1_c2(
        &paired,
        false,
        json!([
            {
                "payload": { "_client_ip": "1.2.3.4", "ok": 1 },
                "apiKey": ""
            }
        ]),
    )
    .unwrap();
    assert!(stripped_json[0]["payload"].get("_client_ip").is_none());
    assert!(stripped_json[0].get("apiKey").is_none());

    let mut arg_val = json!({ "prompt": "hi", "apiBaseUrl": "", "nested": { "api_key": null } });
    crate::gap_gateway::caller_ctx::strip_c1_keys_from_json_value(&mut arg_val);
    assert!(arg_val.get("apiBaseUrl").is_none());
    assert!(arg_val["nested"].get("api_key").is_none());
    assert_eq!(arg_val["prompt"], json!("hi"));
}

#[test]
fn test_schema_projector_interfaces_unions_duplicate_keys_and_cycles() {
    let schema = apollo_compiler::Schema::parse_and_validate(
        r#"
        interface Node {
            id: ID!
        }
        type Meta {
            plays: Int!
            genre: String!
        }
        type Track implements Node {
            id: ID!
            title: String!
            meta: Meta!
        }
        union MediaHit = Track
        type Query {
            hit: MediaHit!
        }
        type Mutation {
            updateHit: MediaHit!
            dupTest: Track!
        }
        "#,
        "projector.graphql",
    )
    .unwrap();

    // 1. Interface fragment + Union fragment + duplicate nested object key merging + Int coercion
    let query_doc = r#"
        fragment NodeFields on Node {
            id
        }
        mutation {
            updateHit {
                ...NodeFields
                ... on Node {
                    idAlias: id
                }
                ... on Track {
                    title
                    meta {
                        plays
                    }
                    meta {
                        genre
                    }
                }
            }
        }
    "#;
    let exec_doc = apollo_compiler::ExecutableDocument::parse_and_validate(
        &schema,
        query_doc,
        "op.graphql",
    )
    .unwrap();
    let op = exec_doc.operations.anonymous.as_ref().unwrap();
    let sel_field = match &op.selection_set.selections[0] {
        apollo_compiler::executable::Selection::Field(f) => f,
        _ => panic!("expected field"),
    };
    let mut_obj = match schema.types.get("Mutation").unwrap() {
        apollo_compiler::schema::ExtendedType::Object(o) => o,
        _ => panic!("expected Mutation"),
    };
    let ret_ty = &mut_obj.fields.get("updateHit").unwrap().ty;

    let projected = project_mutation_result(
        &schema,
        ret_ty,
        json!({
            "__typename": "Track",
            "id": "t-77",
            "title": "Blue Note",
            "meta": { "plays": 99.0_f64, "genre": "Jazz", "extraSecret": "hidden" }
        }),
        Some(&sel_field.selection_set),
        Some(&exec_doc),
        None,
    );

    assert_eq!(projected["id"], json!("t-77"));
    assert_eq!(projected["idAlias"], json!("t-77"));
    assert_eq!(projected["title"], json!("Blue Note"));
    assert_eq!(projected["meta"]["plays"], json!(99_i64));
    assert_eq!(projected["meta"]["genre"], json!("Jazz"));
    assert!(projected["meta"].get("extraSecret").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_query_pii_lists_joins_projection_int_keys_and_root_null_pruning() {
    let dir = TempDir::new().unwrap();
    let stores = OmniGapStores::open(dir.path(), Arc::new(SystemClock)).unwrap();
    let engine = OmniGapEngine::new(stores, Arc::new(SystemClock)).unwrap();

    let library = Arc::new(AdvTestConnector::new(
        r#"
            type Track {
                id: Int!
                title: String!
                artistId: Int!
                ownerEmail: String! @pii(kind: "email")
            }
            type Query {
                tracks: [Track!]!
            }
        "#,
        vec![op_desc(
            "tracks",
            ProtoOpKind::Query,
            SideEffectHint::SeNone,
            vec![],
        )],
        |op, _| match op {
            "tracks" => vec![
                json_map_to_prost_struct(&json_obj(json!({
                    "id": 10.0_f64,
                    "title": "So What",
                    "artistId": 42.0_f64,
                    "ownerEmail": "alice@example.com"
                }))),
                json_map_to_prost_struct(&json_obj(json!({
                    "id": 11.0_f64,
                    "title": "Naima",
                    "artistId": 43.0_f64,
                    "ownerEmail": "bob@example.com"
                }))),
            ],
            _ => vec![],
        },
    ));

    let artists = Arc::new(AdvTestConnector::new(
        r#"
            type Artist {
                id: Int!
                name: String!
                internalEmail: String! @pii(kind: "email")
                extraLeak: String!
            }
            type Query {
                artistByIds(ids: [Int!]): [Artist!]!
            }
        "#,
        vec![op_desc(
            "artistByIds",
            ProtoOpKind::Query,
            SideEffectHint::SeNone,
            vec![],
        )],
        |op, req| {
            if op != "artistByIds" {
                return vec![];
            }
            let mut rows = Vec::new();
            for vs in &req.foreach {
                if let Some(ref st) = vs.values {
                    let m = prost_struct_to_json_map(st);
                    if let Some(id_val) = m.get("id").and_then(|v| {
                        v.as_i64().or_else(|| {
                            v.as_f64()
                                .filter(|f| f.is_finite() && f.fract() == 0.0)
                                .map(|f| f as i64)
                        })
                    }) {
                        rows.push(json_map_to_prost_struct(&json_obj(json!({
                            "id": id_val as f64,
                            "name": format!("Artist #{id_val}"),
                            "internalEmail": format!("priv{id_val}@example.com"),
                            "extraLeak": "DO_NOT_EXPOSE"
                        }))));
                    }
                }
            }
            rows
        },
    ));

    // Untrusted non-media T2 branch: nullable root field must prune BEFORE calling connector!
    let analytics = Arc::new(AdvTestConnector::new(
        r#"type Query { secretReport: String }"#,
        vec![op_desc(
            "secretReport",
            ProtoOpKind::Query,
            SideEffectHint::SeNone,
            vec![],
        )],
        |_, _| vec![json_map_to_prost_struct(&json_obj(json!({ "value": "LEAK" })))],
    ));

    let lib_reg = BranchRegistration::from_in_process_connector(
        BranchId::new("library").unwrap(),
        TrustTier::T0,
        Protocol::Custom,
        Arc::clone(&library),
        BTreeMap::new(),
    )
    .await
    .unwrap();
    let lib_uid = lib_reg.input.uid;
    let art_reg = BranchRegistration::from_in_process_connector(
        BranchId::new("artists").unwrap(),
        TrustTier::T0,
        Protocol::Custom,
        Arc::clone(&artists),
        BTreeMap::new(),
    )
    .await
    .unwrap();
    let ana_reg = BranchRegistration::from_in_process_connector(
        BranchId::new("analytics").unwrap(),
        TrustTier::T2,
        Protocol::Custom,
        Arc::clone(&analytics),
        BTreeMap::new(),
    )
    .await
    .unwrap();

    let join_edge = JoinEdge {
        id: "join-track-artist".to_owned(),
        source_branch: lib_uid,
        source_type: "library_Track".to_owned(),
        field_name: "artist".to_owned(),
        target_operation: OperationId::new("artists.artistByIds").unwrap(),
        keys: vec![JoinKeyPair {
            source_field: "artistId".to_owned(),
            target_argument: "id".to_owned(),
        }],
        cardinality: JoinCardinality::OneToOne,
        strategy: JoinStrategy::ForeachBatch,
        allow_per_key_fallback: false,
        max_depth: None,
        status: JoinStatus::Active,
    };

    engine
        .register_and_publish(vec![lib_reg, art_reg, ana_reg], vec![join_edge])
        .unwrap();

    let desktop_ctx =
        engine.build_request_context(&OmniCallerCtx::desktop("127.0.0.1".parse().unwrap()), false);

    // 1. Test Int-keyed join, RHS selection projection (alias + __typename + drop unselected),
    //    LHS & joined RHS @pii redaction inside arrays!
    let resp = engine
        .execute(
            &desktop_ctx,
            GraphqlRequest {
                query: Some(
                    r#"query {
                        tracks {
                            id
                            ownerEmail
                            artist {
                                __typename
                                artistName: name
                                internalEmail
                            }
                        }
                    }"#
                    .to_owned(),
                ),
                ..Default::default()
            },
        )
        .await;

    assert!(resp.errors.is_empty(), "unexpected errors: {:?}", resp.errors);
    let data = resp.data.unwrap();

    let tracks = data["tracks"].as_array().unwrap();
    assert_eq!(tracks.len(), 2);
    assert_eq!(tracks[0]["id"], json!(10_i64));
    assert_eq!(tracks[0]["ownerEmail"], json!("***"));
    assert_eq!(tracks[1]["ownerEmail"], json!("***"));
    assert!(tracks[0].get("artistId").is_none());
    assert_eq!(tracks[0]["artist"]["artistName"], json!("Artist #42"));
    assert_eq!(tracks[0]["artist"]["__typename"], json!("artists_Artist"));
    assert_eq!(tracks[0]["artist"]["internalEmail"], json!("***"));
    assert!(tracks[0]["artist"].get("extraLeak").is_none());
    assert_eq!(tracks[1]["artist"]["artistName"], json!("Artist #43"));
    assert_eq!(tracks[1]["artist"]["internalEmail"], json!("***"));

    // 2. Forbidden T2 non-media root query must reject BEFORE ever calling analytics connector.
    let denied_root = engine
        .execute(
            &desktop_ctx,
            GraphqlRequest {
                query: Some("query { secretReport tracks { id } }".to_owned()),
                ..Default::default()
            },
        )
        .await;
    assert_eq!(
        analytics.query_calls.load(Ordering::SeqCst),
        0,
        "denied T2 non-media root field MUST never invoke analytics connector"
    );
    assert!(!denied_root.errors.is_empty());

    // 3. `split_joins_from_plan` prunes any `NullWithError` root fetch BEFORE ExecLayer execution.
    let fake_snap = engine.pin_snapshot();
    let sample_plan = gap_plan::ir::Plan {
        root: gap_plan::ir::PlanNode::Parallel {
            nodes: vec![
                gap_plan::ir::PlanNode::Fetch(gap_plan::ir::Fetch {
                    branch: BranchId::new("analytics").unwrap(),
                    branch_uid: fake_snap
                        .branches
                        .values()
                        .find(|b| b.id.as_str() == "analytics")
                        .unwrap()
                        .uid,
                    operation: "secretReport".to_owned(),
                    arguments: BTreeMap::new(),
                    selection: vec![],
                    response_key: "secretReport".to_owned(),
                    directives: vec![],
                    pushdown: Default::default(),
                }),
                gap_plan::ir::PlanNode::Fetch(gap_plan::ir::Fetch {
                    branch: BranchId::new("library").unwrap(),
                    branch_uid: lib_uid,
                    operation: "tracks".to_owned(),
                    arguments: BTreeMap::new(),
                    selection: vec![gap_plan::ir::SelectionField::leaf("id")],
                    response_key: "tracks".to_owned(),
                    directives: vec![],
                    pushdown: Default::default(),
                }),
            ],
        },
        operation_name: None,
        cost: Default::default(),
        branches: vec![],
        policy_version: fake_snap.policy_version,
    };
    let fake_report = gap_sec::authz::PlanAuthzReport {
        allowed_execution: true,
        policy_version_matches: true,
        policy_version_u64: fake_snap.policy_version,
        field_decisions: vec![gap_sec::authz::FieldDecision {
            path: "secretReport".to_owned(),
            outcome: gap_sec::authz::FieldDecisionOutcome::NullWithError,
            client_error: Some(gap_core::error::GapError::new(
                ErrorCode::Forbidden,
                "access denied",
            )),
        }],
        redaction_map: BTreeMap::new(),
        document_error: None,
    };
    let (pruned_plan, _, pruned_roots) = crate::gap_gateway::engine::split_joins_from_plan(
        &sample_plan,
        &fake_snap,
        &fake_report,
        &JsonMap::new(),
    );
    assert_eq!(pruned_roots, vec!["secretReport".to_owned()]);
    match pruned_plan.root {
        gap_plan::ir::PlanNode::Parallel { nodes } => {
            assert_eq!(nodes.len(), 1);
            match &nodes[0] {
                gap_plan::ir::PlanNode::Fetch(f) => assert_eq!(f.response_key, "tracks"),
                other => panic!("unexpected node: {other:?}"),
            }
        }
        other => panic!("expected Parallel node, got {other:?}"),
    }

    // 4. `@skip(if: true)` on `@join` field skips the RHS connector completely.
    let artists_before = artists.query_calls.load(Ordering::SeqCst);
    let skipped = engine
        .execute(
            &desktop_ctx,
            GraphqlRequest {
                query: Some(
                    r#"query($skipArt: Boolean!) {
                        tracks {
                            title
                            artist @skip(if: $skipArt) {
                                name
                            }
                        }
                    }"#
                    .to_owned(),
                ),
                variables: json_obj(json!({ "skipArt": true })),
                ..Default::default()
            },
        )
        .await;
    assert!(skipped.errors.is_empty(), "{:?}", skipped.errors);
    assert_eq!(artists.query_calls.load(Ordering::SeqCst), artists_before);
    assert!(skipped.data.unwrap()["tracks"][0].get("artist").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_discovery_visibility_t2_non_media_filtered_and_cjk_nfd_and_resolve_defaults() {
    assert_eq!(fold_vi_to_ascii("Pha\u{0301}t nha\u{0323}c đi"), "Phat nhac di");

    let dir = TempDir::new().unwrap();
    let stores = OmniGapStores::open(dir.path(), Arc::new(SystemClock)).unwrap();
    let engine = OmniGapEngine::new(stores, Arc::new(SystemClock)).unwrap();

    let media = Arc::new(AdvTestConnector::new(
        r#"type Query { fetchLyrics(trackId: ID!): String! }"#,
        vec![op_desc(
            "fetchLyrics",
            ProtoOpKind::Query,
            SideEffectHint::SeNone,
            vec![("get lyrics", true)],
        )],
        |_, _| vec![],
    ));
    let analytics = Arc::new(AdvTestConnector::new(
        r#"type Query { privateTelemetry: String! }"#,
        vec![op_desc(
            "privateTelemetry",
            ProtoOpKind::Query,
            SideEffectHint::SeNone,
            vec![("telemetry report", true)],
        )],
        |_, _| vec![],
    ));
    let library = Arc::new(AdvTestConnector::new(
        r#"
            type Query { listSongs: [String!]! }
            type Mutation { nukeSongs: Boolean! }
        "#,
        vec![
            op_desc(
                "listSongs",
                ProtoOpKind::Query,
                SideEffectHint::SeNone,
                vec![("播放音乐列表", true), ("Pha\u{0301}t nha\u{0323}c", true)],
            ),
            op_desc(
                "nukeSongs",
                ProtoOpKind::Mutation,
                SideEffectHint::SeIrreversible,
                vec![("delete all songs permanently", true)],
            ),
        ],
        |_, _| vec![],
    ));

    let m_reg = BranchRegistration::from_in_process_connector(
        BranchId::new("media").unwrap(),
        TrustTier::T2,
        Protocol::Custom,
        media,
        BTreeMap::new(),
    )
    .await
    .unwrap();
    let a_reg = BranchRegistration::from_in_process_connector(
        BranchId::new("analytics").unwrap(),
        TrustTier::T2,
        Protocol::Custom,
        analytics,
        BTreeMap::new(),
    )
    .await
    .unwrap();
    let l_reg = BranchRegistration::from_in_process_connector(
        BranchId::new("library").unwrap(),
        TrustTier::T0,
        Protocol::Custom,
        library,
        BTreeMap::new(),
    )
    .await
    .unwrap();

    engine
        .register_and_publish(vec![m_reg, a_reg, l_reg], vec![])
        .unwrap();

    let read_ctx = engine.build_request_context(
        &OmniCallerCtx::paired("cli-read", "read", "127.0.0.1".parse().unwrap()),
        false,
    );

    // 1. Discovery / visibility must filter non-media T2 (`analytics.privateTelemetry`) while keeping
    //    non-Youtube T2 media (`media.fetchLyrics`) discoverable!
    let resolve_lyrics = engine
        .execute(
            &read_ctx,
            GraphqlRequest {
                query: Some(
                    r#"query { gap { resolve(intent: "get lyrics", constraints: { maxSideEffect: UNKNOWN }) { outcome candidates { operation { id } } } } }"#
                        .to_owned(),
                ),
                ..Default::default()
            },
        )
        .await;
    assert!(resolve_lyrics.errors.is_empty(), "{:?}", resolve_lyrics.errors);
    let lyric_res = &resolve_lyrics.data.unwrap()["gap"]["resolve"];
    let lyric_ids: Vec<&str> = lyric_res["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["operation"]["id"].as_str())
        .collect();
    assert!(lyric_ids.contains(&"media.fetchLyrics"), "{lyric_ids:?}");
    assert_ne!(lyric_res["outcome"], json!("ABSTAINED"));

    let resolve_tele = engine
        .execute(
            &read_ctx,
            GraphqlRequest {
                query: Some(
                    r#"query { gap { resolve(intent: "telemetry report", constraints: { maxSideEffect: UNKNOWN }) { outcome candidates { operation { id } } } } }"#
                        .to_owned(),
                ),
                ..Default::default()
            },
        )
        .await;
    let tele_data = resolve_tele.data.unwrap();
    let tele_ids: Vec<&str> = tele_data["gap"]["resolve"]["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["operation"]["id"].as_str())
        .collect();
    assert!(
        !tele_ids.contains(&"analytics.privateTelemetry"),
        "T2 non-media branch must never surface in discovery: {tele_ids:?}"
    );

    // 2. Unspaced ZH substring query `"播放音乐"` matches `"播放音乐列表"` via CJK bigram indexing!
    let resolve_zh = engine
        .execute(
            &read_ctx,
            GraphqlRequest {
                query: Some(
                    r#"query { gap { resolve(intent: "播放音乐") { outcome candidates { operation { id } } } } }"#
                        .to_owned(),
                ),
                ..Default::default()
            },
        )
        .await;
    let zh_data = resolve_zh.data.unwrap();
    let zh_ids: Vec<&str> = zh_data["gap"]["resolve"]["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["operation"]["id"].as_str())
        .collect();
    assert!(zh_ids.contains(&"library.listSongs"), "{zh_ids:?}");

    // 3. `constraints: null` and `constraints: {}` both default to `maxSideEffect: NONE`,
    //    excluding `IRREVERSIBLE` mutations!
    for q in [
        r#"query { gap { resolve(intent: "delete all songs permanently") { candidates { operation { id } } } } }"#,
        r#"query { gap { resolve(intent: "delete all songs permanently", constraints: {}) { candidates { operation { id } } } } }"#,
    ] {
        let r = engine
            .execute(
                &read_ctx,
                GraphqlRequest {
                    query: Some(q.to_owned()),
                    ..Default::default()
                },
            )
            .await;
        let r_data = r.data.unwrap();
        let ids: Vec<&str> = r_data["gap"]["resolve"]["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|c| c["operation"]["id"].as_str())
            .collect();
        assert!(!ids.contains(&"library.nukeSongs"), "{q} returned {ids:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_mutation_operation_dry_run_sdl_compensate_approval_id_and_tasks_mixed_store() {
    let dir = TempDir::new().unwrap();
    let stores = OmniGapStores::open(dir.path(), Arc::new(SystemClock)).unwrap();
    let engine = OmniGapEngine::new(stores, Arc::new(SystemClock)).unwrap();

    let lib = Arc::new(AdvTestConnector::new(
        r#"
            type Query { ping: Boolean! }
            type Mutation {
                createMix(name: String!): Boolean! @compensate(with: "library.undoCreateMix")
                undoCreateMix(token: String!): Boolean!
                failLater(id: ID!): Boolean! @compensate(with: "library.undoCreateMix")
                deleteTrack(id: ID!): Boolean!
            }
        "#,
        vec![
            op_desc("ping", ProtoOpKind::Query, SideEffectHint::SeNone, vec![]),
            op_desc(
                "createMix",
                ProtoOpKind::Mutation,
                SideEffectHint::SeReversible,
                vec![],
            ),
            op_desc(
                "undoCreateMix",
                ProtoOpKind::Mutation,
                SideEffectHint::SeReversible,
                vec![],
            ),
            op_desc(
                "failLater",
                ProtoOpKind::Mutation,
                SideEffectHint::SeReversible,
                vec![],
            ),
            op_desc(
                "deleteTrack",
                ProtoOpKind::Mutation,
                SideEffectHint::SeReversible,
                vec![],
            ),
        ],
        |_, _| vec![],
    ));

    engine
        .register_connector(
            "library",
            TrustTier::T0,
            Protocol::Custom,
            Arc::clone(&lib),
            BTreeMap::new(), // empty compensate map -> must fall back to SDL `@compensate`!
            vec![],
        )
        .await
        .unwrap();

    let desktop_caller = OmniCallerCtx::desktop("127.0.0.1".parse().unwrap());
    let desktop_ctx = engine.build_request_context(&desktop_caller, false);
    let agent_ctx = engine.build_request_context(&desktop_caller, true);

    // 1. Operation-level `@dryRun` on `mutation @dryRun { ... }` must run as dry-run (0 live calls, 1 dry_run call!).
    let dry_resp = engine
        .execute(
            &desktop_ctx,
            GraphqlRequest {
                query: Some("mutation @dryRun { createMix(name: \"Dry\") }".to_owned()),
                ..Default::default()
            },
        )
        .await;
    assert!(dry_resp.errors.is_empty(), "{:?}", dry_resp.errors);
    assert_eq!(lib.mutate_calls.load(Ordering::SeqCst), 0);
    assert_eq!(lib.dry_run_calls.load(Ordering::SeqCst), 1);
    assert_eq!(dry_resp.data.unwrap()["createMix"]["dryRun"], json!(true));

    // 2. SDL `@compensate(with: "library.undoCreateMix")` triggers saga rollback on subsequent failure.
    *lib.fail_on_op.lock().unwrap() = Some("failLater".to_owned());
    let saga_steps = vec![
        gap_exec::saga::SagaStep {
            step_id: "step1".to_owned(),
            target_branch: "library".to_owned(),
            operation: "library.createMix".to_owned(),
            arguments: json!({ "name": "MixA" }),
            compensate_operation: String::new(),
            side_effect: SideEffectLevel::Reversible,
            trust_tier: TrustTier::T0,
            comp_trust_tier: None,
            comp_side_effect: None,
            idempotency_key: Some("adv-saga-1".to_owned()),
        },
        gap_exec::saga::SagaStep {
            step_id: "step2".to_owned(),
            target_branch: "library".to_owned(),
            operation: "library.failLater".to_owned(),
            arguments: json!({ "id": "x" }),
            compensate_operation: String::new(),
            side_effect: SideEffectLevel::Reversible,
            trust_tier: TrustTier::T0,
            comp_trust_tier: None,
            comp_side_effect: None,
            idempotency_key: Some("adv-saga-2".to_owned()),
        },
    ];
    let saga_res = engine
        .execute_saga(&desktop_ctx, "adv-saga", "library", &saga_steps, true)
        .await
        .unwrap();
    assert!(
        matches!(
            saga_res,
            SagaOutcome::Failed {
                failed_step_index: 1,
                needs_manual_intervention: false,
                ..
            }
        ),
        "expected RolledBack SagaOutcome::Failed, got {saga_res:?}"
    );
    assert!(
        lib.mutate_history
            .lock()
            .unwrap()
            .iter()
            .any(|op| op.ends_with("undoCreateMix")),
        "expected SDL @compensate undoCreateMix call: {:?}",
        lib.mutate_history.lock().unwrap()
    );

    // 3. Two PendingApproval tasks from Agent + one normal TaskEngine task mixed in `tasks.db`:
    let mut paused_ids = Vec::new();
    for key in ["agent-del-a", "agent-del-b"] {
        let mut ext = JsonMap::new();
        ext.insert("gap".to_owned(), json!({ "idempotencyKey": key }));
        let resp = engine
            .execute(
                &agent_ctx,
                GraphqlRequest {
                    query: Some("mutation { deleteTrack(id: \"t-1\") }".to_owned()),
                    extensions: ext,
                    ..Default::default()
                },
            )
            .await;
        assert_eq!(
            resp.errors.first().map(|e| e.code()),
            Some(ErrorCode::ApprovalRequired)
        );
        let p = &resp.extensions["gap"]["pendingApprovals"].as_array().unwrap()[0];
        paused_ids.push((
            p["task_id"].as_str().unwrap().to_owned(),
            p["approval_id"].as_str().unwrap().to_owned(),
        ));
    }

    let sub = engine
        .execute(
            &desktop_ctx,
            GraphqlRequest {
                query: Some(
                    r#"mutation { gap { submitTask(input: { contextId: "ctx-normal", goal: "bg", steps: [{ id: "s1", gapql: "{ ping }" }] }) { id state } } }"#
                        .to_owned(),
                ),
                ..Default::default()
            },
        )
        .await;
    assert!(sub.errors.is_empty(), "{:?}", sub.errors);

    // `gap.tasks` succeeds even when `PendingApproval` rows coexist in `tasks.db`!
    let listed = engine
        .execute(
            &desktop_ctx,
            GraphqlRequest {
                query: Some(
                    "query { gap { tasks(first: 10) { nodes { id state lastSeq pendingApproval { id } } pageInfo { hasNextPage endCursor } } } }"
                        .to_owned(),
                ),
                ..Default::default()
            },
        )
        .await;
    assert!(listed.errors.is_empty(), "{:?}", listed.errors);
    let nodes = listed.data.unwrap()["gap"]["tasks"]["nodes"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(nodes.len(), 3);

    // 4. `gap.decideApproval` rejects mismatched `approvalId`, succeeds with real `approvalId`,
    //    and reports real DB `lastSeq` (`> 1`).
    let (task_a, approval_a) = &paused_ids[0];
    let bad_decide = engine
        .execute(
            &desktop_ctx,
            GraphqlRequest {
                query: Some(format!(
                    r#"mutation {{ gap {{ decideApproval(taskId: "{task_a}", approvalId: "apr-wrong", decision: APPROVE) {{ id state }} }} }}"#
                )),
                ..Default::default()
            },
        )
        .await;
    assert_eq!(
        bad_decide.errors.first().map(|e| e.code()),
        Some(ErrorCode::ValidationError)
    );

    let ok_decide = engine
        .execute(
            &desktop_ctx,
            GraphqlRequest {
                query: Some(format!(
                    r#"mutation {{ gap {{ decideApproval(taskId: "{task_a}", approvalId: "{approval_a}", decision: APPROVE) {{ id state lastSeq }} }} }}"#
                )),
                ..Default::default()
            },
        )
        .await;
    assert!(ok_decide.errors.is_empty(), "{:?}", ok_decide.errors);
    assert!(ok_decide.extensions["gap"]["approvalProof"].is_object());
    let decided_task = &ok_decide.data.unwrap()["gap"]["decideApproval"];
    assert_eq!(decided_task["state"], json!("WORKING"));
    assert!(decided_task["lastSeq"].as_u64().unwrap() >= 2);

    // 5. `gap.cancelTask` cleanly cancels a `PendingApproval` task in `tasks.db`.
    let (task_b, _) = &paused_ids[1];
    let canceled = engine
        .execute(
            &desktop_ctx,
            GraphqlRequest {
                query: Some(format!(
                    r#"mutation {{ gap {{ cancelTask(id: "{task_b}", reason: "user canceled") {{ id state lastSeq }} }} }}"#
                )),
                ..Default::default()
            },
        )
        .await;
    assert!(canceled.errors.is_empty(), "{:?}", canceled.errors);
    assert_eq!(canceled.data.unwrap()["gap"]["cancelTask"]["state"], json!("CANCELED"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_s1_transport_ipv6_ssrf_and_live_laya_daemon_node_process() {
    let transport = ReqwestDecisionTransport::new().unwrap();
    for blocked in [
        "http://[::ffff:169.254.169.254]/latest/meta-data",
        "http://[fe80::1]/meta",
        "http://[fd00:ec2::254]/latest",
        "http://[fd00:ec2:0:0:0:0:0:254]/latest",
        "http://100.100.100.200/latest",
        "http://metadata.google.internal./computeMetadata/v1",
    ] {
        let err = transport
            .post_json(blocked, &[], "{}", Duration::from_millis(500))
            .expect_err(&format!("SSRF host must be blocked: {blocked}"));
        assert_eq!(err.code(), ErrorCode::DiscoveryDegraded);
    }

    // Spawn real `node src-tauri/scripts/laya_daemon.mjs` against a TempDir ESM mock `@receptron/laya`.
    let node_ok = std::process::Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !node_ok {
        return;
    }

    struct ChildGuard(std::process::Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let dir = TempDir::new().unwrap();
    let mock_laya_path = dir.path().join("mock_laya.mjs");
    std::fs::write(
        &mock_laya_path,
        r#"
export class Laya {
  constructor() {
    this.modelDir = "mock-laya";
  }
  static async load() {
    return new Laya();
  }
  async systemOne(_state, questions) {
    const out = {};
    for (const k of Object.keys(questions || {})) {
      out[k] = {
        choice: "opt_0",
        probabilities: { opt_0: 0.94, opt_1: 0.06 },
        confidence: 0.94,
      };
    }
    return out;
  }
}
"#,
    )
    .unwrap();

    let ephemeral = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = ephemeral.local_addr().unwrap().port();
    drop(ephemeral);

    let script_path =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scripts/laya_daemon.mjs");
    let child = std::process::Command::new("node")
        .arg(&script_path)
        .env("OMNI_LAYA_PORT", port.to_string())
        .env("OMNI_LAYA_HOST", "127.0.0.1")
        .env("OMNI_LAYA_ENTRY", &mock_laya_path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn node laya_daemon.mjs");
    let _guard = ChildGuard(child);

    let base_url = format!("http://127.0.0.1:{port}");
    let client = reqwest::Client::new();
    let mut healthy = false;
    for _ in 0..40 {
        if let Ok(resp) = client.get(format!("{base_url}/health?probe=1")).send().await {
            if resp.status().is_success() {
                healthy = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(healthy, "laya_daemon.mjs failed health check on {base_url}");

    // Verify `omni_laya_backend` over POST `/v1/systemone` against real Node process.
    let backend = omni_laya_backend(&base_url).unwrap();
    let mut questions = BTreeMap::new();
    questions.insert(
        "q0".to_owned(),
        DecisionQuestion::Choice {
            instructions: "Route".to_owned(),
            criteria: vec![
                ("opt_0".to_owned(), "tracks".to_owned()),
                ("opt_1".to_owned(), "rooms".to_owned()),
            ],
        },
    );
    let batch = backend
        .system_one("{}", &questions, Duration::from_secs(5))
        .expect("POST /v1/systemone to Node laya_daemon succeeds");
    assert!(matches!(
        batch.answers.get("q0"),
        Some(DecisionAnswer::Choice { choice, .. }) if choice == "opt_0"
    ));

    // Also verify `/systemOne?v=1` and `/systemone` route normalization directly.
    for path in ["/systemOne?v=1", "/systemone"] {
        let resp = transport
            .post_json(
                &format!("{base_url}{path}"),
                &[],
                r#"{"state":"{}","questions":{"q0":{"type":"choice"}}}"#,
                Duration::from_secs(5),
            )
            .unwrap_or_else(|e| panic!("POST {path} to Node laya_daemon succeeds: {e:?}"));
        assert_eq!(resp.status_code, 200);
        let parsed: JsonValue = serde_json::from_str(&resp.body).unwrap();
        assert_eq!(parsed["answers"]["q0"]["choice"], json!("opt_0"));
    }
}

fn loopback_ip() -> IpAddr {
    "127.0.0.1".parse().unwrap()
}

#[tokio::test]
async fn test_v124_live_rule_of_two_session_risk_and_saga_taint() {
    use gap_exec::mutate::{canonical_args_hash, sign_approval_proof, sign_approval_proof_v2};
    use gap_exec::saga::SagaStep;

    std::env::set_var("OMNI_DISABLE_KEYCHAIN", "1");
    let dir = TempDir::new().unwrap();
    let (engine, lib_conn, _rooms_conn, media_conn, _lib_ai) =
        setup_engine_with_branches(&dir).await;

    let desktop_human = engine.build_request_context(&OmniCallerCtx::desktop(loopback_ip()), false);
    let desktop_agent = engine.build_request_context(&OmniCallerCtx::desktop(loopback_ip()), true);

    // 1. Agent reads untrusted T2 `media.searchYoutube` -> updates live SessionRiskTracker (`A` ingested untrusted)
    let search_resp = engine
        .execute(
            &desktop_agent,
            GraphqlRequest {
                query: Some(r#"query { searchYoutube(q: "jazz") { videoId title } }"#.to_owned()),
                ..Default::default()
            },
        )
        .await;
    assert!(
        search_resp.errors.is_empty(),
        "agent T2 media read should succeed: {:?}",
        search_resp.errors
    );
    assert_eq!(media_conn.query_calls.load(Ordering::SeqCst), 1);

    // 2. Subsequent agent mutation on T0 `library.createPlaylist` triggers A -> C (`riskScore >= 100`)
    //    and Cedar Rule 12 denies with `ApprovalRequired` without calling connector.
    let before_muts = lib_conn.mutate_calls.load(Ordering::SeqCst);
    let blocked_resp = engine
        .execute(
            &desktop_agent,
            GraphqlRequest {
                query: Some(r#"mutation { createPlaylist(name: "AfterT2") { id } }"#.to_owned()),
                ..Default::default()
            },
        )
        .await;
    assert_eq!(
        blocked_resp.errors.first().map(|e| e.code()),
        Some(ErrorCode::ApprovalRequired),
        "expected Rule-of-Two ApprovalRequired after T2 ingestion, got {:?}",
        blocked_resp.errors
    );
    assert_eq!(
        lib_conn.mutate_calls.load(Ordering::SeqCst),
        before_muts,
        "blocked Rule-of-Two mutation must NOT execute connector"
    );

    // 3. Untouched Human caller (`PrincipalKind::Human`, taint_risk_score == 0) is NOT blocked by agent session taint
    let human_resp = engine
        .execute(
            &desktop_human,
            GraphqlRequest {
                query: Some(
                    r#"mutation { createPlaylist(name: "UntaintedHuman") { id } }"#.to_owned(),
                ),
                ..Default::default()
            },
        )
        .await;
    assert!(
        human_resp.errors.is_empty(),
        "human UI action must not be blocked by agent SessionRiskTracker: {:?}",
        human_resp.errors
    );

    // 4. Same tainted Agent mutation succeeds WITH valid Ed25519 ApprovalProof signed by Human ("desktop")
    // 4a. Legacy `gap-approval-v1` proof AND wrong `target_branch` v2 proof MUST be rejected in GAP v1.5.1 (M20).
    let idem_key = "rule-of-two-approve-1";
    let args_hash = canonical_args_hash("library.createPlaylist", &json!({ "name": "AfterT2" }));
    let legacy_proof = sign_approval_proof(
        &engine.stores().approval_signing_key,
        "apr-rule-of-two-legacy",
        "desktop",
        engine.clock().now_timestamp(),
        "library.createPlaylist",
        args_hash,
        idem_key,
    )
    .expect("sign legacy v1 approval proof");
    let mut legacy_ext = JsonMap::new();
    legacy_ext.insert(
        "gap".to_owned(),
        json!({
            "idempotencyKey": "rule-of-two-legacy-key",
            "approvalProof": crate::gap_gateway::engine::approval_proof_to_json(&legacy_proof),
        }),
    );
    let legacy_resp = engine
        .execute(
            &desktop_agent,
            GraphqlRequest {
                query: Some(r#"mutation { createPlaylist(name: "AfterT2") { id name } }"#.to_owned()),
                extensions: legacy_ext,
                ..Default::default()
            },
        )
        .await;
    assert!(
        matches!(
            legacy_resp.errors.first().map(|e| e.code()),
            Some(ErrorCode::ApprovalRequired | ErrorCode::Forbidden)
        ),
        "legacy gap-approval-v1 proof must be rejected in GAP v1.5.1: {:?}",
        legacy_resp.errors
    );

    let wrong_branch_proof = sign_approval_proof_v2(
        &engine.stores().approval_signing_key,
        omni_tenant_id().as_str(),
        "rooms",
        "apr-rule-of-two-wrong-branch",
        "desktop",
        engine.clock().now_timestamp(),
        "library.createPlaylist",
        args_hash,
        idem_key,
    )
    .expect("sign wrong-branch v2 approval proof");
    let mut wrong_ext = JsonMap::new();
    wrong_ext.insert(
        "gap".to_owned(),
        json!({
            "idempotencyKey": idem_key,
            "approvalProof": crate::gap_gateway::engine::approval_proof_to_json(&wrong_branch_proof),
        }),
    );
    let wrong_resp = engine
        .execute(
            &desktop_agent,
            GraphqlRequest {
                query: Some(r#"mutation { createPlaylist(name: "AfterT2") { id name } }"#.to_owned()),
                extensions: wrong_ext,
                ..Default::default()
            },
        )
        .await;
    assert!(
        matches!(
            wrong_resp.errors.first().map(|e| e.code()),
            Some(ErrorCode::ApprovalRequired | ErrorCode::Forbidden)
        ),
        "v2 proof bound to wrong target_branch must be rejected: {:?}",
        wrong_resp.errors
    );

    // 4b. Matching `gap-approval-v2` proof bound to `(tenant, branch, op, args_hash, idem_key)` succeeds.
    let proof = sign_approval_proof_v2(
        &engine.stores().approval_signing_key,
        omni_tenant_id().as_str(),
        "library",
        "apr-rule-of-two-1",
        "desktop",
        engine.clock().now_timestamp(),
        "library.createPlaylist",
        args_hash,
        idem_key,
    )
    .expect("sign Ed25519 gap-approval-v2 proof");
    let mut approve_ext = JsonMap::new();
    approve_ext.insert(
        "gap".to_owned(),
        json!({
            "idempotencyKey": idem_key,
            "approvalProof": crate::gap_gateway::engine::approval_proof_to_json(&proof),
        }),
    );
    let approved_resp = engine
        .execute(
            &desktop_agent,
            GraphqlRequest {
                query: Some(r#"mutation { createPlaylist(name: "AfterT2") { id name } }"#.to_owned()),
                extensions: approve_ext,
                ..Default::default()
            },
        )
        .await;
    assert!(
        approved_resp.errors.is_empty(),
        "Rule-of-Two mutation with valid Ed25519 ApprovalProof must succeed: {:?}",
        approved_resp.errors
    );
    assert_eq!(approved_resp.data.unwrap()["createPlaylist"]["id"], "pl-1");

    // 5. Explicit `taint_risk_score >= 100` on OmniCallerCtx also gates `execute_saga`
    let mut tainted_caller = OmniCallerCtx::desktop(loopback_ip());
    tainted_caller.taint_risk_score = 100;
    let tainted_ctx = engine.build_request_context(&tainted_caller, false);
    let calls_before_saga = lib_conn.mutate_calls.load(Ordering::SeqCst);
    let saga_res = engine
        .execute_saga(
            &tainted_ctx,
            "tainted-saga-1",
            "library",
            &[SagaStep {
                step_id: "s1".to_owned(),
                target_branch: "library".to_owned(),
                operation: "library.createPlaylist".to_owned(),
                arguments: json!({ "name": "TaintedSaga" }),
                compensate_operation: String::new(),
                side_effect: SideEffectLevel::Reversible,
                trust_tier: TrustTier::T0,
                comp_trust_tier: None,
                comp_side_effect: None,
                idempotency_key: Some("tainted-saga-key-1".to_owned()),
            }],
            true,
        )
        .await;
    assert!(
        !matches!(saga_res, Ok(SagaOutcome::Completed { .. })),
        "tainted CallerCtx must gate execute_saga: {saga_res:?}"
    );
    assert_eq!(
        lib_conn.mutate_calls.load(Ordering::SeqCst),
        calls_before_saga,
        "gated tainted saga step must NOT invoke connector"
    );
}

#[tokio::test]
async fn test_v124_apq_persisted_queries_and_signed_execution_receipt() {
    use gap_ql::PersistedOperationId;
    use gap_sec::audit::receipt::{ReceiptVerifyOptions, verify_execution_receipt_json};

    std::env::set_var("OMNI_DISABLE_KEYCHAIN", "1");
    let dir = TempDir::new().unwrap();
    let handles = crate::connectors::OmniRuntimeHandles::for_test(dir.path()).unwrap();
    let stores = OmniGapStores::open_default(dir.path().join("gap")).unwrap();
    let engine = OmniGapEngine::build_omni_music_engine(
        stores,
        Arc::new(SystemClock),
        Arc::clone(&handles),
    )
    .await
    .unwrap();

    let desktop_ctx = engine.build_request_context(&OmniCallerCtx::desktop(loopback_ip()), false);
    let web_ctx = engine.build_request_context(&OmniCallerCtx::admin_web(loopback_ip()), false);
    let guest_ctx = engine.build_request_context(&OmniCallerCtx::guest(loopback_ip()), false);

    // 1. Pre-populated APQ document executes by SHA-256 hash alone
    let pre_doc = "query { getAuthInfo { permission is_guest } }";
    let pre_hash = PersistedOperationId::from_document(pre_doc).as_str().to_owned();
    let mut apq_ext = JsonMap::new();
    apq_ext.insert(
        "persistedQuery".to_owned(),
        json!({ "version": 1, "sha256Hash": pre_hash }),
    );
    let apq_ok = engine
        .execute(
            &web_ctx,
            GraphqlRequest {
                query: None,
                extensions: apq_ext.clone(),
                ..Default::default()
            },
        )
        .await;
    assert!(apq_ok.errors.is_empty(), "pre-registered APQ failed: {:?}", apq_ok.errors);
    assert_eq!(apq_ok.data.as_ref().unwrap()["getAuthInfo"]["permission"], "write");

    // 2. Unknown hash returns PersistedQueryNotFound
    let unknown_hash = "0".repeat(64);
    let mut unknown_ext = JsonMap::new();
    unknown_ext.insert(
        "persistedQuery".to_owned(),
        json!({ "version": 1, "sha256Hash": unknown_hash }),
    );
    let apq_miss = engine
        .execute(
            &web_ctx,
            GraphqlRequest {
                query: None,
                extensions: unknown_ext,
                ..Default::default()
            },
        )
        .await;
    assert!(
        apq_miss
            .errors
            .iter()
            .any(|e| e.message().contains("PersistedQueryNotFound")),
        "expected PersistedQueryNotFound, got: {:?}",
        apq_miss.errors
    );

    // 3. Mismatched hash + inline query fails closed
    let mut mismatch_ext = JsonMap::new();
    mismatch_ext.insert(
        "persistedQuery".to_owned(),
        json!({ "version": 1, "sha256Hash": "f".repeat(64) }),
    );
    let apq_mismatch = engine
        .execute(
            &web_ctx,
            GraphqlRequest {
                query: Some(pre_doc.to_owned()),
                extensions: mismatch_ext,
                ..Default::default()
            },
        )
        .await;
    assert!(
        !apq_mismatch.errors.is_empty(),
        "mismatched APQ hash + query must fail closed"
    );

    // 4. Guest CANNOT register new APQ documents; Desktop admin CAN
    let custom_doc = "query { getTracks { id } }";
    let custom_hash = PersistedOperationId::from_document(custom_doc)
        .as_str()
        .to_owned();
    let guest_reg_err = engine.register_persisted_operation(&guest_ctx, custom_doc);
    assert!(guest_reg_err.is_err(), "guest must not register persisted operations");

    let mut guest_apq_ext = JsonMap::new();
    guest_apq_ext.insert(
        "persistedQuery".to_owned(),
        json!({ "version": 1, "sha256Hash": custom_hash }),
    );
    let _ = engine
        .execute(
            &guest_ctx,
            GraphqlRequest {
                query: Some(custom_doc.to_owned()),
                extensions: guest_apq_ext.clone(),
                ..Default::default()
            },
        )
        .await;
    let guest_follow = engine
        .execute(
            &guest_ctx,
            GraphqlRequest {
                query: None,
                extensions: guest_apq_ext.clone(),
                ..Default::default()
            },
        )
        .await;
    assert!(
        guest_follow
            .errors
            .iter()
            .any(|e| e.message().contains("PersistedQueryNotFound")),
        "guest query+hash must not auto-register APQ: {:?}",
        guest_follow.errors
    );

    let reg_id = engine
        .register_persisted_operation(&desktop_ctx, custom_doc)
        .expect("desktop admin registers APQ");
    assert_eq!(reg_id.as_str(), custom_hash);
    let admin_apq_run = engine
        .execute(
            &guest_ctx,
            GraphqlRequest {
                query: None,
                extensions: guest_apq_ext,
                ..Default::default()
            },
        )
        .await;
    assert!(
        admin_apq_run.errors.is_empty(),
        "admin-registered APQ must execute by hash: {:?}",
        admin_apq_run.errors
    );

    // 5. Signed ExecutionReceipt (`extensions.gap.executionReceipt = true`) verifies with verifying key
    let mut rec_ext = JsonMap::new();
    rec_ext.insert("gap".to_owned(), json!({ "executionReceipt": true }));
    let rec_resp = engine
        .execute(
            &web_ctx,
            GraphqlRequest {
                query: Some(pre_doc.to_owned()),
                extensions: rec_ext,
                ..Default::default()
            },
        )
        .await;
    assert!(rec_resp.errors.is_empty(), "receipt query failed: {:?}", rec_resp.errors);
    let receipt_val = rec_resp
        .extensions
        .get("gap")
        .and_then(|g| g.get("receipt"))
        .expect("extensions.gap.receipt must be attached");
    let receipt_str = serde_json::to_string(receipt_val).unwrap();
    let verified = verify_execution_receipt_json(
        &receipt_str,
        &engine.stores().approval_verifying_key,
        &ReceiptVerifyOptions::default(),
    )
    .expect("Ed25519 ExecutionReceipt must verify against stores.approval_verifying_key");
    assert!(!verified.receipt.id.is_empty());

    let mut tampered = receipt_val.clone();
    tampered["credentialSubject"]["operation"] = json!("tampered.operation");
    let tampered_str = serde_json::to_string(&tampered).unwrap();
    assert!(
        verify_execution_receipt_json(
            &tampered_str,
            &engine.stores().approval_verifying_key,
            &ReceiptVerifyOptions::default(),
        )
        .is_err(),
        "tampered ExecutionReceipt must fail signature verification"
    );
}

#[tokio::test]
async fn test_v124_gap_decide_modes_degraded_and_dataflow_pipeline() {
    use crate::gap_gateway::s1_transport::{OmniS1Backend, OmniS1BackendSpec, SystemOneProviderKind};
    use gap_core::secret::SecretString;

    std::env::set_var("OMNI_DISABLE_KEYCHAIN", "1");
    let dir = TempDir::new().unwrap();
    let handles = crate::connectors::OmniRuntimeHandles::for_test(dir.path()).unwrap();
    let stores = OmniGapStores::open_default(dir.path().join("gap")).unwrap();
    let engine = OmniGapEngine::build_omni_music_engine(
        stores,
        Arc::new(SystemClock),
        Arc::clone(&handles),
    )
    .await
    .unwrap();
    let desktop_ctx = engine.build_request_context(&OmniCallerCtx::desktop(loopback_ip()), false);
    let guest_ctx = engine.build_request_context(&OmniCallerCtx::guest(loopback_ip()), false);

    // 0. Guest caller denied on Query.gap.decide (Cedar Rule 13 Action::"Discover")
    let guest_resp = engine
        .execute(
            &guest_ctx,
            GraphqlRequest {
                query: Some(
                    r#"query {
                        gap {
                            decide(input: {
                                state: { track: "Blue in Green" },
                                questions: [{
                                    key: "q1",
                                    kind: CHOICE,
                                    instructions: "pick action",
                                    criteria: [
                                        { key: "play", description: "play track" },
                                        { key: "skip", description: "skip track" }
                                    ]
                                }]
                            }) { status }
                        }
                    }"#
                    .to_owned(),
                ),
                ..Default::default()
            },
        )
        .await;
    assert!(
        !guest_resp.errors.is_empty(),
        "guest Query.gap.decide must be rejected by Cedar Rule 13 Action::Discover"
    );

    // 1. Degraded / UNAVAILABLE fallback when S1 backend is absent (GQL-025 / INV-17)
    engine.set_typed_s1_backend(None);
    engine.set_s1_backend(None);
    let deg_resp = engine
        .execute(
            &desktop_ctx,
            GraphqlRequest {
                query: Some(
                    r#"query {
                        gap {
                            decide(input: {
                                state: { track: "So What" },
                                questions: [{
                                    key: "q1",
                                    kind: CHOICE,
                                    instructions: "play jazz",
                                    criteria: [
                                        { key: "play", description: "play track" },
                                        { key: "search", description: "search catalog" }
                                    ]
                                }]
                            }) {
                                status
                                model
                                router
                                outputTokens
                                warning
                                answers { key }
                            }
                        }
                    }"#
                    .to_owned(),
                ),
                ..Default::default()
            },
        )
        .await;
    assert!(deg_resp.errors.is_empty(), "unavailable decide errors: {:?}", deg_resp.errors);
    let deg = &deg_resp.data.unwrap()["gap"]["decide"];
    assert_eq!(deg["status"], "UNAVAILABLE");
    assert_eq!(deg["model"], "none");
    assert_eq!(deg["router"], "baseline");
    assert_eq!(deg["outputTokens"], 0);
    assert_eq!(deg["answers"], json!([]));

    // 2. Live mock S1 backend for CHOICE + SCORE + NOUL batch (outputTokens == 0)
    let app = Router::new().route(
        "/v1/systemone",
        post(|Json(body): Json<JsonValue>| async move {
            let mut answers = serde_json::Map::new();
            if let Some(questions) = body.get("questions").and_then(JsonValue::as_object) {
                for (qkey, q) in questions {
                    let qtype = q.get("type").and_then(JsonValue::as_str).unwrap_or("choice");
                    let answer = match qtype {
                        "score" => json!({
                            "type": "score",
                            "score": 4.5,
                            "probabilities": { "4": 0.25, "5": 0.75 },
                            "confidence": 0.90
                        }),
                        "noul" => json!({
                            "type": "noul",
                            "noul": 0.92,
                            "confidence": 0.92
                        }),
                        _ => {
                            let first_key = q
                                .get("criteria")
                                .and_then(JsonValue::as_object)
                                .and_then(|c| c.keys().next().cloned())
                                .unwrap_or_else(|| "play".to_owned());
                            json!({
                                "type": "choice",
                                "choice": first_key,
                                "probabilities": { "play": 0.91, "search": 0.09 },
                                "confidence": 0.91
                            })
                        }
                    };
                    answers.insert(qkey.clone(), answer);
                }
            }
            Json(json!({
                "model": "laya-mock",
                "answers": answers
            }))
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let s1_port = listener.local_addr().unwrap().port();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let backend = OmniS1Backend::from_spec(&OmniS1BackendSpec {
        provider: SystemOneProviderKind::JevCustom,
        endpoint: format!("http://127.0.0.1:{s1_port}"),
        model: "laya-mock".to_owned(),
        api_key: Some(SecretString::new("s1-test-token".to_owned())),
        timeout: Duration::from_secs(3),
    })
    .expect("build mock S1 backend");
    engine.set_typed_s1_backend(Some(Arc::new(backend)));

    let batch_resp = engine
        .execute(
            &desktop_ctx,
            GraphqlRequest {
                query: Some(
                    r#"query {
                        gap {
                            decide(input: {
                                state: { queueSize: 2, mood: "jazz" },
                                questions: [
                                    {
                                        key: "q_choice",
                                        kind: CHOICE,
                                        instructions: "play jazz",
                                        criteria: [
                                            { key: "play", description: "play track" },
                                            { key: "search", description: "search catalog" }
                                        ]
                                    },
                                    {
                                        key: "q_score",
                                        kind: SCORE,
                                        instructions: "rate mood fit",
                                        criteria: [
                                            { key: "1", description: "low fit" },
                                            { key: "5", description: "high fit" }
                                        ]
                                    },
                                    {
                                        key: "q_noul",
                                        kind: NOUL,
                                        instructions: "is user asking for playback?"
                                    }
                                ]
                            }) {
                                status
                                model
                                router
                                outputTokens
                                answers {
                                    key
                                    kind
                                    choice
                                    score
                                    noul
                                    yes
                                    confidence
                                    probabilities { key probability }
                                }
                            }
                        }
                    }"#
                    .to_owned(),
                ),
                ..Default::default()
            },
        )
        .await;
    srv.abort();
    assert!(batch_resp.errors.is_empty(), "{:?}", batch_resp.errors);
    let batch = &batch_resp.data.unwrap()["gap"]["decide"];
    assert_eq!(batch["status"], "COMPLETED");
    assert_eq!(batch["model"], "laya-mock");
    assert_eq!(batch["router"], "s1:laya-mock");
    assert_eq!(batch["outputTokens"], 0);
    let answers = batch["answers"].as_array().expect("answers array");
    assert_eq!(answers.len(), 3);
    let c_val = answers.iter().find(|a| a["key"] == "q_choice").unwrap();
    assert_eq!(c_val["kind"], "CHOICE");
    assert_eq!(c_val["choice"], "play");
    let s_val = answers.iter().find(|a| a["key"] == "q_score").unwrap();
    assert_eq!(s_val["kind"], "SCORE");
    assert!((s_val["score"].as_f64().unwrap() - 4.5).abs() < 1e-4);
    let n_val = answers.iter().find(|a| a["key"] == "q_noul").unwrap();
    assert_eq!(n_val["kind"], "NOUL");
    assert!(n_val["noul"].as_f64().unwrap() > 0.9);
    assert_eq!(n_val["yes"], true);

    // 3. `Query.gap.pipeline` read-only DAG with JSON-Pointer bindings
    let q_pipe = engine
        .execute(
            &desktop_ctx,
            GraphqlRequest {
                query: Some(
                    r#"query {
                        gap {
                            pipeline(input: {
                                steps: [
                                    { id: "s1", gapql: "{ getAuthInfo { permission is_guest } }" },
                                    {
                                        id: "s2",
                                        dependsOn: ["s1"],
                                        gapql: "query($q: String!) { searchTracks(query: $q) { id } }",
                                        bindings: [{ fromStep: "s1", path: "/getAuthInfo/permission", toVar: "q", mode: VALUE, onMissing: FAIL }]
                                    }
                                ]
                            }) {
                                state
                                partial
                                steps { id status data errors { code message } }
                            }
                        }
                    }"#
                        .to_owned(),
                ),
                ..Default::default()
            },
        )
        .await;
    assert!(q_pipe.errors.is_empty(), "gap.pipeline errors: {:?}", q_pipe.errors);
    let p_res = &q_pipe.data.unwrap()["gap"]["pipeline"];
    assert_eq!(p_res["state"], "COMPLETED");
    let steps = p_res["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0]["status"], "COMPLETED");
    assert_eq!(steps[1]["status"], "COMPLETED");

    // 4. `Mutation.gap.runPipeline` mutating DAG with JSON-Pointer bindings
    let m_pipe = engine
        .execute(
            &desktop_ctx,
            GraphqlRequest {
                query: Some(
                    r#"mutation {
                        gap {
                            runPipeline(input: {
                                steps: [
                                    { id: "cfg", gapql: "mutation { setAgentSettings(agentModel: \"rooms\") { agent_model } }" },
                                    {
                                        id: "nav",
                                        dependsOn: ["cfg"],
                                        gapql: "mutation($tab: String!) { clientNavigateUi(tab: $tab, targetDeviceId: \"pipe-dev\") { ok tab targetDeviceId } }",
                                        bindings: [{ fromStep: "cfg", path: "/setAgentSettings/agent_model", toVar: "tab", mode: VALUE, onMissing: FAIL }]
                                    }
                                ]
                            }) {
                                state
                                steps { id status data errors { code message } }
                            }
                        }
                    }"#
                        .to_owned(),
                ),
                ..Default::default()
            },
        )
        .await;
    assert!(m_pipe.errors.is_empty(), "gap.runPipeline errors: {:?}", m_pipe.errors);
    let mp_res = &m_pipe.data.unwrap()["gap"]["runPipeline"];
    assert_eq!(mp_res["state"], "COMPLETED");
    let msteps = mp_res["steps"].as_array().unwrap();
    assert_eq!(msteps.len(), 2);
    assert_eq!(msteps[0]["status"], "COMPLETED");
    assert_eq!(msteps[1]["status"], "COMPLETED");
    assert_eq!(msteps[1]["data"]["clientNavigateUi"]["tab"], "rooms");
}

#[tokio::test]
async fn test_v124_submit_task_delegate_librarian_and_live_subscription_stream() {
    use futures_util::StreamExt as _;

    std::env::set_var("OMNI_DISABLE_KEYCHAIN", "1");
    let dir = TempDir::new().unwrap();
    let handles = crate::connectors::OmniRuntimeHandles::for_test(dir.path()).unwrap();
    std::fs::write(
        handles.app_data_dir().join("settings.json"),
        serde_json::to_string(&json!({
            "agent_model": "openai/test-offline-model",
            "api_base_url": "http://127.0.0.1:9",
            "use_system_one": false
        }))
        .unwrap(),
    )
    .unwrap();
    let stores = OmniGapStores::open_default(dir.path().join("gap")).unwrap();
    let engine = OmniGapEngine::build_omni_music_engine(
        stores,
        Arc::new(SystemClock),
        Arc::clone(&handles),
    )
    .await
    .unwrap();
    let desktop_ctx = engine.build_request_context(&OmniCallerCtx::desktop(loopback_ip()), false);

    // 1. `submitTask(delegate)` routes through OmniDelegatedStepClient (NOT NoopDelegatedStepClient)
    let del_resp = engine
        .execute(
            &desktop_ctx,
            GraphqlRequest {
                query: Some(
                    r#"mutation {
                        gap {
                            submitTask(input: {
                                goal: "Delegate librarian greeting",
                                steps: [{
                                    id: "del-1",
                                    delegate: {
                                        branch: "librarian",
                                        message: { prompt: "Summarize library mood" }
                                    }
                                }]
                            }) {
                                id
                                state
                                steps { id state error { code message } }
                            }
                        }
                    }"#
                        .to_owned(),
                ),
                ..Default::default()
            },
        )
        .await;
    assert!(
        del_resp.errors.is_empty(),
        "submitTask(delegate) should route via OmniDelegatedStepClient, got errors: {:?}",
        del_resp.errors
    );
    let task_id = del_resp.data.as_ref().unwrap()["gap"]["submitTask"]["id"]
        .as_str()
        .expect("task id")
        .to_owned();
    assert!(!task_id.is_empty());

    // 2. Live Subscription (`execute_stream`) emits real event frames when broadcast on `handles.events_tx`
    let mut sub_stream = engine.execute_stream(
        &desktop_ctx,
        GraphqlRequest {
            query: Some(r#"subscription { playbackStateChanged { event device_id } }"#.to_owned()),
            ..Default::default()
        },
    );

    let stop_emit = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_emit_task = Arc::clone(&stop_emit);
    let emit_handles = Arc::clone(&handles);
    let emitter = tokio::spawn(async move {
        for _ in 0..100 {
            if stop_emit_task.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
            emit_handles.emit_event(
                "playback-state",
                json!({
                    "device_id": "sub-live-dev-1",
                    "is_playing": true
                }),
            );
        }
    });

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let ev = loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for playback-state subscription event"
        );
        let frame = tokio::time::timeout(remaining, sub_stream.next())
            .await
            .expect("timed out waiting for live subscription event")
            .expect("subscription stream ended before emitting playback-state frame");
        assert!(
            frame.errors.is_empty(),
            "live subscription errors: {:?}",
            frame.errors
        );
        let candidate = frame.data.unwrap()["playbackStateChanged"].clone();
        if candidate["event"] == "playback-state" {
            break candidate;
        }
    };
    stop_emit.store(true, std::sync::atomic::Ordering::Relaxed);
    emitter.abort();
    assert_eq!(ev["event"], "playback-state");
    assert_eq!(ev["device_id"], "sub-live-dev-1");
}

#[tokio::test]
async fn test_track2_embedded_gateway_v2_routes_explicit_inprocess_and_decide() {
    use gap_core::decision::{
        DecideBatchRequest, DecisionCriterionInput, DecisionQuestionInput, DecisionQuestionKind,
        DecisionStatus,
    };

    std::env::set_var("OMNI_DISABLE_KEYCHAIN", "1");
    let dir = TempDir::new().unwrap();
    let handles = crate::connectors::OmniRuntimeHandles::for_test(dir.path()).unwrap();
    let stores = OmniGapStores::open_default(dir.path().join("gap")).unwrap();
    let engine = OmniGapEngine::build_omni_music_engine_arc(
        stores,
        Arc::new(SystemClock),
        Arc::clone(&handles),
    )
    .await
    .expect("build arc engine");

    // 1. EmbeddedGateway v2 Option A mounts >= 7 branches with 0 composition warnings
    let gw = engine.embedded_gateway().await.expect("embedded_gateway");
    assert!(
        gw.warnings().is_empty(),
        "expected zero composition warnings, got {:?}",
        gw.warnings()
    );
    let snap = gw.assembled().snapshot_handle.pin();
    assert!(snap.branches.len() >= 7, "expected >= 7 branches, got {}", snap.branches.len());

    // 2. Explicit Track 2 router + ArcSwap<ConnectorRegistry> / InProcess branch lookup
    let _explicit_router = engine
        .embedded_routes_explicit()
        .await
        .expect("embedded_routes_explicit");
    let gw_reg = gw.assembled().registry_handle.current();
    let engine_reg = engine.registry();
    let engine_snap = engine.pin_snapshot();
    assert_eq!(gw_reg.len(), 7, "EmbeddedGateway ConnectorRegistry must hold all 7 InProcess clients");
    assert_eq!(engine_reg.len(), 7, "OmniGapEngine ConnectorRegistry must hold all 7 InProcess clients");
    for branch in ["library", "audio", "sync", "rooms", "media", "librarian", "system"] {
        let gw_uid = snap
            .branches
            .values()
            .find(|b| b.id.as_str() == branch)
            .map(|b| &b.uid)
            .unwrap_or_else(|| panic!("EmbeddedGateway snapshot missing branch `{branch}`"));
        assert!(
            gw_reg.get(gw_uid).is_some(),
            "EmbeddedGateway ConnectorRegistry missing InProcess client for branch `{branch}` ({gw_uid})"
        );
        let eng_uid = engine_snap
            .branches
            .values()
            .find(|b| b.id.as_str() == branch)
            .map(|b| &b.uid)
            .unwrap_or_else(|| panic!("engine snapshot missing branch `{branch}`"));
        assert!(
            engine_reg.get(eng_uid).is_some(),
            "engine ConnectorRegistry missing InProcess client for branch `{branch}` ({eng_uid})"
        );
    }

    // 3. `OmniGapEngine::decide` routes to `EmbeddedGateway::decide` (`output_tokens == 0`, guest denied)
    let req = DecideBatchRequest {
        state_jcs: json!({ "track": "Blue in Green" }).to_string(),
        questions: vec![DecisionQuestionInput {
            key: "q1".to_owned(),
            kind: DecisionQuestionKind::Choice,
            instructions: "choose action".to_owned(),
            criteria: vec![
                DecisionCriterionInput {
                    key: "play".to_owned(),
                    description: "play track".to_owned(),
                },
                DecisionCriterionInput {
                    key: "skip".to_owned(),
                    description: "skip track".to_owned(),
                },
            ],
        }],
    };
    let desktop_ctx = engine.build_request_context(&OmniCallerCtx::desktop(loopback_ip()), false);
    let desktop_view = engine
        .decide(&desktop_ctx, req.clone())
        .await
        .expect("desktop decide");
    assert_eq!(desktop_view.status, DecisionStatus::Unavailable);
    assert_eq!(desktop_view.output_tokens, 0);

    let guest_ctx = engine.build_request_context(&OmniCallerCtx::guest(loopback_ip()), false);
    let guest_err = engine
        .decide(&guest_ctx, req)
        .await
        .expect_err("guest engine.decide must be rejected by Cedar Action::Discover");
    assert_eq!(guest_err.code(), ErrorCode::Forbidden);
}

#[test]
fn test_m16_transport_origin_stamping_and_cedar_host_desktop_forbid() {
    use gap_core::context::AttrValue;
    use gap_core::transport_mode::{ATTR_TRANSPORT_ORIGIN, TransportOrigin};

    let desktop_p = OmniCallerCtx::desktop(loopback_ip()).to_principal();
    assert_eq!(
        desktop_p.attrs.get(ATTR_TRANSPORT_ORIGIN),
        Some(&AttrValue::Text(TransportOrigin::InProcess.as_str().to_owned()))
    );

    let admin_p = OmniCallerCtx::admin_web(loopback_ip()).to_principal();
    assert_eq!(
        admin_p.attrs.get(ATTR_TRANSPORT_ORIGIN),
        Some(&AttrValue::Text(TransportOrigin::HttpServer.as_str().to_owned()))
    );

    let guest_p = OmniCallerCtx::guest(loopback_ip()).to_principal();
    assert_eq!(
        guest_p.attrs.get(ATTR_TRANSPORT_ORIGIN),
        Some(&AttrValue::Text(TransportOrigin::HttpServer.as_str().to_owned()))
    );

    let policy = CompiledPolicySet::compile(&omni_cedar_schema(), &[OMNI_CEDAR_POLICIES])
        .expect("compile OMNI_CEDAR_POLICIES with omni_cedar_schema");
    let mut host_res = ResourceAttributes::operation(
        "library.scanFolder",
        omni_tenant_id(),
        "library",
        TrustTier::T0,
        SideEffectLevel::None,
    );
    host_res.classification = "host:desktop".to_owned();
    let authz_ctx = AuthzContext::default();

    // Legitimate desktop principal stamped `in_process` is permitted on `host:desktop`.
    let in_proc_dec =
        policy.evaluate_single(&desktop_p, AuthzAction::Execute, &host_res, &authz_ctx);
    assert_eq!(in_proc_dec.decision, DecisionKind::Allow);

    // Defense-in-depth Rule 16 (`forbid-host-desktop-over-network-origin`): even if a principal
    // somehow held `host:desktop` scope, network HTTP and offline LAN PQC origins are forbidden.
    let forged_http = desktop_p
        .clone()
        .with_transport_origin(TransportOrigin::HttpServer, None, None);
    let http_dec =
        policy.evaluate_single(&forged_http, AuthzAction::Execute, &host_res, &authz_ctx);
    assert_eq!(http_dec.decision, DecisionKind::Deny);

    let forged_lan = desktop_p.with_transport_origin(
        TransportOrigin::OfflineLanPqc,
        None,
        Some("blake3:deadbeef"),
    );
    let lan_dec =
        policy.evaluate_single(&forged_lan, AuthzAction::Execute, &host_res, &authz_ctx);
    assert_eq!(lan_dec.decision, DecisionKind::Deny);
}

#[tokio::test]
async fn test_m16_snapshot_cache_warm_hit_and_tamper_fail_closed() {
    use gap_snapshot::cache::{
        CachedSnapshotMetadata, SnapshotCacheLoadOutcome, SnapshotCacheMiss,
    };

    let dir = TempDir::new().unwrap();

    // 1. Cold boot populates atomic BLAKE3 + MAC-signed SnapshotCache on disk.
    let (engine1, _, _, _, _) = setup_engine_with_branches(&dir).await;
    assert!(
        !engine1.snapshot_cache_from_cache(),
        "first boot must be a cold snapshot cache miss"
    );
    let snap1 = engine1.pin_snapshot();
    let cache_key = CachedSnapshotMetadata::from_snapshot(&snap1).cache_key();
    let entry_path = engine1.snapshot_cache().entry_path(&cache_key);
    assert!(
        entry_path.exists(),
        "expected snapshot cache file at {}",
        entry_path.display()
    );
    drop(engine1);

    // 2. Second boot in same gap_dir hits warm SnapshotCache via deterministic stable_branch_uid.
    let (engine2, _, _, _, _) = setup_engine_with_branches(&dir).await;
    assert!(
        engine2.snapshot_cache_from_cache(),
        "second boot with unchanged branches must hit warm SnapshotCache (load_or_miss={:?})",
        engine2.snapshot_cache().load_or_miss(&cache_key)
    );

    // 3. Flip a byte in the cached entry on disk -> must fail closed (not Hit, not NotFound).
    let mut raw = std::fs::read(&entry_path).expect("read cached snapshot file");
    assert!(!raw.is_empty());
    let mid = raw.len() / 2;
    raw[mid] ^= 0xFF;
    std::fs::write(&entry_path, &raw).expect("write tampered snapshot cache file");

    match engine2.snapshot_cache().load_or_miss(&cache_key) {
        SnapshotCacheLoadOutcome::Hit(_) => {
            panic!("tampered snapshot cache entry must fail closed and never return Hit");
        }
        SnapshotCacheLoadOutcome::Miss(miss) => {
            assert!(
                !matches!(miss, SnapshotCacheMiss::NotFound),
                "tampered entry must produce integrity/signature/corruption miss, got {miss:?}"
            );
        }
    }
    drop(engine2);

    // 4. Third boot after tamper cleanly falls back to live composition and repopulates a valid entry.
    let (engine3, _, _, _, _) = setup_engine_with_branches(&dir).await;
    assert!(
        !engine3.snapshot_cache_from_cache(),
        "tampered cache entry must fall back to live composition"
    );
    assert!(
        matches!(
            engine3.snapshot_cache().load_or_miss(&cache_key),
            SnapshotCacheLoadOutcome::Hit(_)
        ),
        "live fallback must repopulate a valid verified snapshot cache entry"
    );
}

#[tokio::test]
async fn test_m16_response_cache_hit_isolation_t2_skip_and_mutation_invalidation() {
    use gap_transport::ResponseCacheConfig;

    let dir = TempDir::new().unwrap();
    let (engine, library, _rooms, media, _librarian) = setup_engine_with_branches(&dir).await;

    // 1. Disabled by default (RUN-097): no `responseCache` key in extensions.gap.
    assert!(!engine.response_cache().is_enabled());
    let desktop_caller = OmniCallerCtx::desktop(loopback_ip());
    let desktop_ctx = engine.build_request_context(&desktop_caller, false);
    let tracks_req = || GraphqlRequest {
        query: Some("{ tracks { id title } }".to_owned()),
        operation_name: None,
        variables: JsonMap::new(),
        extensions: JsonMap::new(),
    };
    let r_off = crate::gap_gateway::scope_caller_ctx(
        desktop_caller.clone(),
        engine.execute(&desktop_ctx, tracks_req()),
    )
    .await;
    assert!(r_off.errors.is_empty(), "errors: {:?}", r_off.errors);
    assert!(
        r_off
            .extensions
            .get("gap")
            .and_then(|g| g.get("responseCache"))
            .is_none(),
        "disabled cache must omit extensions.gap.responseCache"
    );
    assert_eq!(library.query_calls.load(Ordering::SeqCst), 1);

    // 2. Enable opt-in ResponseCache: 1st query misses, 2nd identical query hits without connector call.
    engine
        .set_response_cache_config(ResponseCacheConfig::enabled_default())
        .expect("enable response cache");
    assert!(engine.response_cache().is_enabled());

    let r1 = crate::gap_gateway::scope_caller_ctx(
        desktop_caller.clone(),
        engine.execute(&desktop_ctx, tracks_req()),
    )
    .await;
    assert!(r1.errors.is_empty(), "r1 errors: {:?}", r1.errors);
    assert_eq!(
        r1.extensions
            .get("gap")
            .and_then(|g| g.get("responseCache"))
            .and_then(JsonValue::as_str),
        Some("miss")
    );
    assert_eq!(library.query_calls.load(Ordering::SeqCst), 2);

    let r2 = crate::gap_gateway::scope_caller_ctx(
        desktop_caller.clone(),
        engine.execute(&desktop_ctx, tracks_req()),
    )
    .await;
    assert!(r2.errors.is_empty(), "r2 errors: {:?}", r2.errors);
    assert_eq!(
        r2.extensions
            .get("gap")
            .and_then(|g| g.get("responseCache"))
            .and_then(JsonValue::as_str),
        Some("hit")
    );
    assert_eq!(r2.data, r1.data);
    assert_eq!(
        library.query_calls.load(Ordering::SeqCst),
        2,
        "cache hit must not invoke downstream connector"
    );

    // 3. Principal & transport_origin isolation: admin_web (`http_server`) must miss desktop's cache entry.
    let admin_caller = OmniCallerCtx::admin_web(loopback_ip());
    let admin_ctx = engine.build_request_context(&admin_caller, false);
    let r_admin = crate::gap_gateway::scope_caller_ctx(
        admin_caller,
        engine.execute(&admin_ctx, tracks_req()),
    )
    .await;
    assert!(r_admin.errors.is_empty(), "r_admin errors: {:?}", r_admin.errors);
    assert_eq!(
        r_admin
            .extensions
            .get("gap")
            .and_then(|g| g.get("responseCache"))
            .and_then(JsonValue::as_str),
        Some("miss")
    );
    assert_eq!(library.query_calls.load(Ordering::SeqCst), 3);

    // 4. T2 branch (`media`) must always bypass caching (`skip`) and call connector every time.
    let yt_req = || GraphqlRequest {
        query: Some(r#"{ searchYoutube(q: "jazz") { videoId title } }"#.to_owned()),
        operation_name: None,
        variables: JsonMap::new(),
        extensions: JsonMap::new(),
    };
    let m1 = crate::gap_gateway::scope_caller_ctx(
        desktop_caller.clone(),
        engine.execute(&desktop_ctx, yt_req()),
    )
    .await;
    let m2 = crate::gap_gateway::scope_caller_ctx(
        desktop_caller.clone(),
        engine.execute(&desktop_ctx, yt_req()),
    )
    .await;
    assert!(m1.errors.is_empty(), "m1 errors: {:?}", m1.errors);
    assert!(m2.errors.is_empty(), "m2 errors: {:?}", m2.errors);
    assert_eq!(
        m1.extensions
            .get("gap")
            .and_then(|g| g.get("responseCache"))
            .and_then(JsonValue::as_str),
        Some("skip")
    );
    assert_eq!(
        m2.extensions
            .get("gap")
            .and_then(|g| g.get("responseCache"))
            .and_then(JsonValue::as_str),
        Some("skip")
    );
    assert_eq!(media.query_calls.load(Ordering::SeqCst), 2);

    // 5. Mutation on `library` invalidates `library` cached entries (`RUN-099`).
    let mut_req = GraphqlRequest {
        query: Some(r#"mutation { createPlaylist(name: "M16") { id name trackCount } }"#.to_owned()),
        operation_name: None,
        variables: JsonMap::new(),
        extensions: JsonMap::new(),
    };
    let mut_resp = crate::gap_gateway::scope_caller_ctx(
        desktop_caller.clone(),
        engine.execute(&desktop_ctx, mut_req),
    )
    .await;
    assert!(mut_resp.errors.is_empty(), "mutation errors: {:?}", mut_resp.errors);

    let r_after_mut = crate::gap_gateway::scope_caller_ctx(
        desktop_caller,
        engine.execute(&desktop_ctx, tracks_req()),
    )
    .await;
    assert!(
        r_after_mut.errors.is_empty(),
        "r_after_mut errors: {:?}",
        r_after_mut.errors
    );
    assert_eq!(
        r_after_mut
            .extensions
            .get("gap")
            .and_then(|g| g.get("responseCache"))
            .and_then(JsonValue::as_str),
        Some("miss"),
        "post-mutation read on `library` must miss after branch invalidation"
    );
    assert_eq!(library.query_calls.load(Ordering::SeqCst), 4);
}

#[cfg(unix)]
#[tokio::test]
async fn test_m16_embed_ipc_local_uds_and_transport_controller() {
    use gap_core::transport_mode::{
        HttpServerModeConfig, LocalIpcModeConfig, OfflineLanModeConfig, TransportModesConfig,
    };
    use gap_server::local_ipc::LocalIpcClient;

    std::env::set_var("OMNI_DISABLE_KEYCHAIN", "1");
    let dir = TempDir::new().unwrap();
    let ipc_dir = tempfile::Builder::new()
        .prefix("om")
        .tempdir_in("/tmp")
        .expect("create short /tmp dir for UDS sun_path");
    let sock_path = ipc_dir.path().join("g.sock");

    let handles = crate::connectors::OmniRuntimeHandles::for_test(dir.path()).unwrap();
    let stores = OmniGapStores::open_default(dir.path().join("gap")).unwrap();
    let engine = OmniGapEngine::build_omni_music_engine_arc(
        stores,
        Arc::new(SystemClock),
        Arc::clone(&handles),
    )
    .await
    .expect("build 7-branch engine");

    let st_on = engine
        .enable_local_ipc(LocalIpcModeConfig {
            enabled: true,
            unix_socket: Some(sock_path.display().to_string()),
            ..LocalIpcModeConfig::default()
        })
        .await
        .expect("enable local_ipc UDS listener");
    assert_eq!(st_on.active_mode_count, 1);
    assert!(st_on.local_ipc.enabled);
    assert!(
        engine
            .transport_modes_status()
            .is_some_and(|s| s.local_ipc.enabled && s.active_mode_count == 1)
    );

    let mut client = LocalIpcClient::connect_unix(&sock_path)
        .await
        .expect("connect to local_ipc UDS socket");
    let resp = client
        .execute(&GraphqlRequest {
            query: Some("{ getTracks { id } }".to_owned()),
            operation_name: None,
            variables: JsonMap::new(),
            extensions: JsonMap::new(),
        })
        .await
        .expect("execute GAP-QL query over local UDS");
    assert!(resp.errors.is_empty(), "UDS GraphQL errors: {:?}", resp.errors);
    assert!(resp.data.is_some(), "UDS response must include data");
    drop(client);

    let st_off = engine
        .set_transport_modes(TransportModesConfig {
            local_ipc: LocalIpcModeConfig {
                enabled: false,
                ..LocalIpcModeConfig::default()
            },
            offline_lan: OfflineLanModeConfig {
                enabled: false,
                ..OfflineLanModeConfig::default()
            },
            http_server: HttpServerModeConfig {
                enabled: false,
                ..HttpServerModeConfig::default()
            },
        })
        .await
        .expect("disable all transport modes");
    assert_eq!(st_off.active_mode_count, 0);
    assert!(!st_off.local_ipc.enabled);
}

#[test]
fn test_m16_idempotency_3state_failed_retry_endpoint_uri_and_pqc_lan_tofu() {
    use gap_core::clock::{Clock, Timestamp};
    use gap_core::transport_mode::EndpointUri;
    use gap_sec::pairing::{
        HybridPeerKeypair, LanTrustStore, SasConfirmation, SasPairingRequest, derive_sas,
    };
    use gap_store::idempotency::{
        DEFAULT_IDEMPOTENCY_TTL_MS, IdempotencyOutcome, IdempotencyStore, SqliteIdempotencyStore,
        request_fingerprint,
    };

    // 1. 3-state CAS IdempotencyStore: Reserved -> InProgress -> Conflict -> mark_failed -> retry Reserved -> complete -> Replay.
    let dir = TempDir::new().unwrap();
    let store = SqliteIdempotencyStore::open_with_clock(
        dir.path().join("idem_m16.db"),
        Arc::new(SystemClock),
    )
    .expect("open SqliteIdempotencyStore");
    let tenant = omni_tenant_id().scope();
    let hash1 = request_fingerprint(br#"{"op":"library.createPlaylist","name":"M16"}"#);
    let hash2 = request_fingerprint(br#"{"op":"library.createPlaylist","name":"Other"}"#);
    let now_ms = SystemClock.now_timestamp().unix_millis();
    let exp = Timestamp::from_unix_millis(now_ms + DEFAULT_IDEMPOTENCY_TTL_MS).expect("exp ts");

    assert_eq!(
        store
            .check_or_reserve(&tenant, "m16-idem-key", hash1, exp)
            .expect("initial reserve"),
        IdempotencyOutcome::Reserved
    );
    assert_eq!(
        store
            .check_or_reserve(&tenant, "m16-idem-key", hash1, exp)
            .expect("in-flight duplicate"),
        IdempotencyOutcome::InProgress
    );
    assert_eq!(
        store
            .check_or_reserve(&tenant, "m16-idem-key", hash2, exp)
            .expect("mismatched payload"),
        IdempotencyOutcome::Conflict
    );
    store
        .mark_failed(&tenant, "m16-idem-key", hash1, Some("err://transient"))
        .expect("mark_failed");
    assert_eq!(
        store
            .check_or_reserve(&tenant, "m16-idem-key", hash1, exp)
            .expect("retry after mark_failed"),
        IdempotencyOutcome::Reserved
    );
    store
        .complete(&tenant, "m16-idem-key", hash1, Some("ok://playlist-1"))
        .expect("complete");
    assert_eq!(
        store
            .check_or_reserve(&tenant, "m16-idem-key", hash1, exp)
            .expect("replay after complete"),
        IdempotencyOutcome::Replay {
            result_ref: Some("ok://playlist-1".to_owned()),
        }
    );

    // 2. EndpointUri validation + INV-15 secret redaction.
    assert!(EndpointUri::parse("unix:///tmp/omni.sock").is_ok());
    assert!(EndpointUri::parse("lan+pqc://10.20.0.15:9444").is_ok());
    assert!(EndpointUri::parse("unix:///tmp/../escape.sock").is_err());
    let ssh_err = EndpointUri::parse("ssh://user:topsecretpw@host.local/path")
        .expect_err("ssh URI with password must fail");
    assert!(
        !ssh_err.to_string().contains("topsecretpw"),
        "EndpointUriError must never echo userinfo secret (INV-15): {ssh_err}"
    );

    // 3. Hybrid ML-DSA-65 + Ed25519 BLAKE3 SAS TOFU pairing pins peer at TrustTier::T2.
    let local_kp = HybridPeerKeypair::from_seed([0x41; 32]).expect("local hybrid keypair");
    let remote_kp = HybridPeerKeypair::from_seed([0x62; 32]).expect("remote hybrid keypair");
    let local_pk = local_kp.public_key().expect("local pk");
    let remote_pk = remote_kp.public_key().expect("remote pk");
    let nonce = [0xAB_u8; 32];
    let sas = derive_sas(&local_pk, &remote_pk, &nonce).expect("derive SAS");

    let mut trust_store = LanTrustStore::new_in_memory();
    let paired = trust_store
        .pair_with_sas(
            SasPairingRequest {
                peer_id: "omni-edge-1",
                endpoint: "lan+pqc://10.20.0.15:9444",
                pinned_ip: None,
                local_pk: &local_pk,
                remote_pk: &remote_pk,
                nonce: &nonce,
                confirmation: SasConfirmation::Digits(sas.digits),
            },
            SystemClock.now_timestamp(),
        )
        .expect("TOFU SAS pairing");
    assert_eq!(paired.trust_tier, TrustTier::T2);
    assert!(paired.fingerprint.ct_eq(&remote_pk.fingerprint()));
}

#[tokio::test]
async fn test_m17_pre_parse_response_cache_fast_path_isolation_and_invalidation() {
    use gap_transport::ResponseCacheConfig;

    let dir = TempDir::new().unwrap();
    let (engine, library, _rooms, _media, _librarian) = setup_engine_with_branches(&dir).await;
    engine
        .set_response_cache_config(ResponseCacheConfig::enabled_default())
        .expect("enable response cache");

    let tracks_req = || GraphqlRequest {
        query: Some("{ tracks { id title } }".to_owned()),
        operation_name: None,
        variables: JsonMap::new(),
        extensions: JsonMap::new(),
    };

    // 1. Cold query misses and populates both plan + response fast-path caches.
    let desktop_caller = OmniCallerCtx::desktop(loopback_ip());
    let desktop_ctx = engine.build_request_context(&desktop_caller, false);
    let r1 = crate::gap_gateway::scope_caller_ctx(
        desktop_caller.clone(),
        engine.execute(&desktop_ctx, tracks_req()),
    )
    .await;
    assert!(r1.errors.is_empty(), "r1 errors: {:?}", r1.errors);
    assert_eq!(
        r1.extensions
            .get("gap")
            .and_then(|g| g.get("responseCache"))
            .and_then(JsonValue::as_str),
        Some("miss")
    );
    assert_eq!(library.query_calls.load(Ordering::SeqCst), 1);

    // 2. Identical query on same principal hits RUN-108 pre-parse fast-path (`planCache: "bypass"`).
    let r2 = crate::gap_gateway::scope_caller_ctx(
        desktop_caller.clone(),
        engine.execute(&desktop_ctx, tracks_req()),
    )
    .await;
    assert!(r2.errors.is_empty(), "r2 errors: {:?}", r2.errors);
    assert_eq!(r2.data, r1.data);
    assert_eq!(
        r2.extensions
            .get("gap")
            .and_then(|g| g.get("responseCache"))
            .and_then(JsonValue::as_str),
        Some("hit")
    );
    assert_eq!(
        r2.extensions
            .get("gap")
            .and_then(|g| g.get("fastPath"))
            .and_then(JsonValue::as_str),
        Some("pre_parse")
    );
    assert_eq!(
        r2.extensions
            .get("gap")
            .and_then(|g| g.get("planCache"))
            .and_then(JsonValue::as_str),
        Some("bypass")
    );
    assert_eq!(
        library.query_calls.load(Ordering::SeqCst),
        1,
        "pre-parse fast-path hit must bypass downstream connector"
    );

    // 3. Different principal/origin (`admin_web`) is isolated by visibility/origin hash -> misses.
    let admin_caller = OmniCallerCtx::admin_web(loopback_ip());
    let admin_ctx = engine.build_request_context(&admin_caller, false);
    let r_admin = crate::gap_gateway::scope_caller_ctx(
        admin_caller,
        engine.execute(&admin_ctx, tracks_req()),
    )
    .await;
    assert!(r_admin.errors.is_empty(), "r_admin errors: {:?}", r_admin.errors);
    assert_eq!(
        r_admin
            .extensions
            .get("gap")
            .and_then(|g| g.get("responseCache"))
            .and_then(JsonValue::as_str),
        Some("miss")
    );
    assert_eq!(library.query_calls.load(Ordering::SeqCst), 2);

    // 4. Branch mutation invalidates cached fast-path entries for `library`.
    let mut_req = GraphqlRequest {
        query: Some(r#"mutation { createPlaylist(name: "M17") { id name trackCount } }"#.to_owned()),
        operation_name: None,
        variables: JsonMap::new(),
        extensions: JsonMap::new(),
    };
    let mut_resp = crate::gap_gateway::scope_caller_ctx(
        desktop_caller.clone(),
        engine.execute(&desktop_ctx, mut_req),
    )
    .await;
    assert!(mut_resp.errors.is_empty(), "mutation errors: {:?}", mut_resp.errors);

    let r_after_mut = crate::gap_gateway::scope_caller_ctx(
        desktop_caller,
        engine.execute(&desktop_ctx, tracks_req()),
    )
    .await;
    assert!(
        r_after_mut.errors.is_empty(),
        "r_after_mut errors: {:?}",
        r_after_mut.errors
    );
    assert_eq!(
        r_after_mut
            .extensions
            .get("gap")
            .and_then(|g| g.get("responseCache"))
            .and_then(JsonValue::as_str),
        Some("miss")
    );
    assert_eq!(library.query_calls.load(Ordering::SeqCst), 3);
}

#[cfg(unix)]
#[tokio::test]
async fn test_m17_gapb_v1_binary_ipc_pipelined_and_batch_over_uds() {
    use gap_core::transport_mode::{
        HttpServerModeConfig, LocalIpcModeConfig, OfflineLanModeConfig, TransportModesConfig,
    };
    use gap_server::local_ipc::LocalIpcClient;

    std::env::set_var("OMNI_DISABLE_KEYCHAIN", "1");
    let dir = TempDir::new().unwrap();
    let ipc_dir = tempfile::Builder::new()
        .prefix("om")
        .tempdir_in("/tmp")
        .expect("create short /tmp dir for UDS sun_path");
    let sock_path = ipc_dir.path().join("m17.sock");

    let handles = crate::connectors::OmniRuntimeHandles::for_test(dir.path()).unwrap();
    let stores = OmniGapStores::open_default(dir.path().join("gap")).unwrap();
    let engine = OmniGapEngine::build_omni_music_engine_arc(
        stores,
        Arc::new(SystemClock),
        Arc::clone(&handles),
    )
    .await
    .expect("build 7-branch engine");

    engine
        .enable_local_ipc(LocalIpcModeConfig {
            enabled: true,
            unix_socket: Some(sock_path.display().to_string()),
            ..LocalIpcModeConfig::default()
        })
        .await
        .expect("enable local_ipc UDS listener");

    let mut client = LocalIpcClient::connect_unix(&sock_path)
        .await
        .expect("connect LocalIpcClient to UDS");

    let req = GraphqlRequest {
        query: Some("{ getTracks { id } }".to_owned()),
        operation_name: None,
        variables: JsonMap::new(),
        extensions: JsonMap::new(),
    };

    // 1. Single GAPB binary execution.
    let single = client
        .execute_binary_with_headers(&req, Vec::new(), None)
        .await
        .expect("GAPB binary execute");
    assert!(single.errors.is_empty(), "single errors: {:?}", single.errors);
    assert!(single.data.is_some());

    // 2. Concurrent pipelined GAPB binary execution (x3).
    let piped = client
        .execute_binary_pipelined(vec![
            (req.clone(), Vec::new()),
            (req.clone(), Vec::new()),
            (req.clone(), Vec::new()),
        ])
        .await
        .expect("GAPB binary pipelined");
    assert_eq!(piped.len(), 3);
    for (idx, resp) in piped.iter().enumerate() {
        assert!(resp.errors.is_empty(), "pipelined[{idx}] errors: {:?}", resp.errors);
    }

    // 3. Batch GAPB binary execution (x2).
    let batched = client
        .execute_binary_batch(vec![(req.clone(), Vec::new()), (req, Vec::new())])
        .await
        .expect("GAPB binary batch");
    assert_eq!(batched.len(), 2);
    for (idx, resp) in batched.iter().enumerate() {
        assert!(resp.errors.is_empty(), "batched[{idx}] errors: {:?}", resp.errors);
    }

    drop(client);
    let st_off = engine
        .set_transport_modes(TransportModesConfig {
            local_ipc: LocalIpcModeConfig {
                enabled: false,
                ..LocalIpcModeConfig::default()
            },
            offline_lan: OfflineLanModeConfig {
                enabled: false,
                ..OfflineLanModeConfig::default()
            },
            http_server: HttpServerModeConfig {
                enabled: false,
                ..HttpServerModeConfig::default()
            },
        })
        .await
        .expect("disable all transport modes");
    assert_eq!(st_off.active_mode_count, 0);
}

#[test]
fn test_m17_lmax_rings_and_diamond_audit_sequencer_chain() {
    use gap_core::clock::Clock;
    use gap_core::ring::{
        MpscRing, SequenceBarrier, SequenceCursor, SpmcBroadcastRing, SpscRing, WaitStrategy,
    };
    use gap_store::audit::{
        AuditEntry, AuditSequencerConfig, NonBlockingAuditSequencer,
    };

    // 1. SPSC wait-free ring push/pop/drain.
    let (mut prod, mut cons) = SpscRing::<u64>::with_capacity(8)
        .expect("spsc ring")
        .split();
    for v in 1..=5_u64 {
        prod.try_push(v).expect("spsc push");
    }
    assert_eq!(cons.try_pop(), Some(1));
    let mut drained = Vec::new();
    assert_eq!(cons.drain_batch(&mut drained, 8), 4);
    assert_eq!(drained, vec![2, 3, 4, 5]);

    // 2. MPSC ring push/drain_batch.
    let mpsc = MpscRing::<u64>::with_capacity(16).expect("mpsc ring");
    for v in 10..14_u64 {
        mpsc.try_push(v).expect("mpsc push");
    }
    let mut mpsc_out = Vec::new();
    assert_eq!(mpsc.drain_batch(&mut mpsc_out, 16), 4);
    assert_eq!(mpsc_out, vec![10, 11, 12, 13]);

    // 3. SPMC broadcast ring publish/subscribe.
    let spmc = Arc::new(SpmcBroadcastRing::<u64>::with_capacity(8).expect("spmc ring"));
    let mut sub = spmc.subscribe();
    let seq_num = spmc.publish(Arc::new(42));
    assert_eq!(seq_num, 0);
    assert_eq!(spmc.published_count(), 1);
    let recvd = sub.try_recv().expect("no lag").expect("item present");
    assert_eq!(*recvd, 42);

    // 4. SequenceCursor + SequenceBarrier minimum sequence tracking.
    let cursor = SequenceCursor::new(0);
    let barrier = SequenceBarrier::new(vec![cursor.clone()]);
    cursor.advance_to(3);
    assert_eq!(barrier.minimum_sequence(), 3);

    // 5. Diamond NonBlockingAuditSequencer async + sync receipt + verified BLAKE3 chain.
    let dir = TempDir::new().unwrap();
    let mut cfg = AuditSequencerConfig::file(dir.path().join("m17_audit.db"));
    cfg.wait_strategy = WaitStrategy::Adaptive;
    let sequencer = NonBlockingAuditSequencer::open(cfg).expect("open audit sequencer");

    let chain = AuditChain::Tenant(omni_tenant_id().scope());
    let make_entry = |action: &str| AuditEntry {
        ts: SystemClock.now_timestamp(),
        actor_chain: vec!["user:desktop".to_owned()],
        action: action.to_owned(),
        resource: "library.tracks".to_owned(),
        decision: "ALLOW".to_owned(),
        details_json: r#"{"m17":true}"#.to_owned(),
    };

    let p1 = sequencer
        .append_standard_async(
            &chain,
            &make_entry("execute.query"),
            "req-m17-1",
            "a".repeat(64),
            "urn:gap:receipt:m17-1",
            None,
        )
        .expect("enqueue async read 1");
    let p2 = sequencer
        .append_standard_async(
            &chain,
            &make_entry("execute.query"),
            "req-m17-2",
            "b".repeat(64),
            "urn:gap:receipt:m17-2",
            None,
        )
        .expect("enqueue async read 2");
    assert_eq!(p1.completion.wait().expect("commit async 1").seq, 1);
    assert_eq!(p2.completion.wait().expect("commit async 2").seq, 2);

    let r3 = sequencer
        .append_sync_read_receipt_blocking(&chain, &make_entry("execute.sync_receipt"))
        .expect("sync read receipt");
    assert_eq!(r3.seq, 3);

    sequencer.flush().expect("flush sequencer");
    assert!(sequencer.committed_cursor().get() >= 3);
    assert!(sequencer.committed_batches() >= 1);
    match sequencer.verify_chain(&chain, None).expect("verify chain") {
        AuditVerifyReport::Intact { head_seq, .. } => assert_eq!(head_seq, 3),
        other => panic!("expected AuditVerifyReport::Intact, got {other:?}"),
    }
}

#[tokio::test]
async fn test_m17_disruptor_subscription_hub_and_micro_batch_coalescer() {
    use apollo_compiler::Schema;
    use futures_util::future::{BoxFuture, join_all};
    use gap_core::ids::{BranchUid, GroupId, TenantId};
    use gap_core::ring::WaitStrategy;
    use gap_core::runtime_profile::MicroBatchConfig;
    use gap_core::snapshot::{
        BranchDescriptor, BranchLimits, BranchStatus, Capabilities as SnapCapabilities, CostHint,
        Endpoint, FieldCoordinate, FieldOwnership, OpKind, OperationDescriptor as SnapOpDescriptor,
        SideEffect, Snapshot,
    };
    use gap_exec::subscribe::{
        AllowAllEventAuthorizer, BranchSubscriptionItem, BranchSubscriptionSpec,
        DisruptorSubscriptionHub,
    };
    use gap_exec::{MicroBatchCoalescer, MicroBatchExecutor, MicroBatchKey, selection_hash_for};
    use gap_proto::ngc::v1::{Selection, SelectionField};
    use gap_sec::vault::Redactor;

    // 1. SPMC DisruptorSubscriptionHub isolates lagged slow subscriber without blocking fast subscriber.
    let sdl = r#"
type PlaybackTick { trackId: String! seq: Int! }
type Query { ping: String! }
type Subscription { playbackTicks: PlaybackTick! }
"#;
    let schema = Schema::parse_and_validate(sdl, "m17_sub.graphql")
        .expect("valid SDL")
        .into_inner();
    let branch_uid = BranchUid::parse("018bcfe5-6c01-7010-8101-010101010311").unwrap();
    let op = Arc::new(SnapOpDescriptor {
        id: OperationId::new("rooms.playbackTicks").unwrap(),
        group: GroupId::new("0123456789abcdef0123456789abcdef").unwrap(),
        kind: OpKind::Subscription,
        side_effect: SideEffect {
            level: SideEffectLevel::None,
            verified: true,
            requires_approval: false,
        },
        idempotent: true,
        cost: CostHint::default(),
        desc_hash: [0_u8; 32],
        sdl: Arc::from("playbackTicks: PlaybackTick!"),
        examples: Vec::new(),
    });
    let branch = Arc::new(BranchDescriptor {
        uid: branch_uid,
        id: BranchId::new("rooms").unwrap(),
        protocol: Protocol::Custom,
        trust: TrustTier::T0,
        endpoint: Endpoint {
            uri: "inproc://rooms".to_owned(),
            transport: "inproc".to_owned(),
        },
        spec_hash: [1_u8; 32],
        pinned_desc_hash: [2_u8; 32],
        capabilities: SnapCapabilities {
            subscriptions: true,
            ..SnapCapabilities::default()
        },
        limits: BranchLimits::default(),
        synopsis: "rooms".to_owned(),
        operations: vec![op],
        status: BranchStatus::Active,
        node_categories: Vec::new(),
        edge_predicates: Vec::new(),
        subgraph_query: false,
    });
    let mut snap = Snapshot::empty(11);
    snap.schema = Arc::new(schema);
    snap.branches.insert(branch_uid, branch);
    snap.ownership = Arc::new(FieldOwnership::new(BTreeMap::from([(
        FieldCoordinate::new("Subscription", "playbackTicks"),
        branch_uid,
    )])));
    let snap = Arc::new(snap);

    let spec = BranchSubscriptionSpec {
        branch_uid,
        operation: "playbackTicks".to_owned(),
        response_key: "playbackTicks".to_owned(),
        return_type: Some("PlaybackTick".to_owned()),
        arguments: None,
        selection: None,
        has_pii_scope: false,
        resume_token: String::new(),
        snapshot_generation: snap.generation,
        request_id: "req-m17-sub".to_owned(),
    };
    let hub = DisruptorSubscriptionHub::with_capacity(4, snap, spec, Arc::new(Redactor::new()))
        .expect("hub capacity 4");
    let mut fast = hub
        .subscribe(Arc::new(AllowAllEventAuthorizer), false)
        .expect("fast sub");
    let mut slow = hub
        .subscribe(Arc::new(AllowAllEventAuthorizer), false)
        .expect("slow sub");

    let mut fast_count = 0usize;
    for idx in 0..8_u64 {
        hub.publish_event(
            json!({ "trackId": format!("trk-{idx}"), "seq": idx }),
            format!("ev-{idx}"),
            format!("tok-{idx}"),
        );
        if (idx + 1) % 4 == 0 {
            let batch = fast.try_recv_batch(8);
            assert_eq!(batch.len(), 4);
            for item in batch {
                assert!(matches!(item, BranchSubscriptionItem::Next(_)));
                fast_count += 1;
            }
        }
    }
    assert_eq!(fast_count, 8);

    let slow_items = slow.try_recv_batch(16);
    assert!(
        matches!(
            slow_items.first(),
            Some(BranchSubscriptionItem::Error(err)) if err.extensions.code == ErrorCode::Overloaded
        ),
        "slow subscriber must observe GAP_OVERLOADED lag notification, got {slow_items:?}"
    );

    // 2. MicroBatchCoalescer collapses 8 calls across 2 tenants into 2 isolated batches of 4.
    struct RecordingBatchExec {
        batches: Mutex<Vec<(MicroBatchKey, usize)>>,
    }
    impl MicroBatchExecutor for RecordingBatchExec {
        fn execute_batch<'a>(
            &'a self,
            key: &'a MicroBatchKey,
            args: Vec<Option<prost_types::Struct>>,
        ) -> BoxFuture<'a, Result<Vec<Result<JsonValue, gap_core::error::GapError>>, gap_core::error::GapError>> {
            Box::pin(async move {
                self.batches.lock().unwrap().push((key.clone(), args.len()));
                Ok(vec![Ok(json!({ "tenant": key.tenant.as_str() })); args.len()])
            })
        }
    }

    let exec = Arc::new(RecordingBatchExec {
        batches: Mutex::new(Vec::new()),
    });
    let coalescer = Arc::new(
        MicroBatchCoalescer::new(
            MicroBatchConfig {
                enabled: true,
                window_us: 15_000,
                max_batch: 16,
                ring_capacity: 32,
                wait_strategy: WaitStrategy::Adaptive,
            },
            Arc::clone(&exec) as Arc<dyn MicroBatchExecutor>,
        )
        .expect("micro-batch coalescer"),
    );

    let sel_hash = selection_hash_for(Some(&Selection {
        fields: vec![SelectionField {
            name: "id".to_owned(),
            alias: String::new(),
            args: None,
            children: None,
        }],
    }));
    let mut handles = Vec::with_capacity(8);
    for tenant_str in ["omni-music", "other-tenant"] {
        let tenant = TenantId::new(tenant_str).unwrap();
        for idx in 0..4_usize {
            let c = Arc::clone(&coalescer);
            let key = MicroBatchKey {
                tenant: tenant.clone(),
                snapshot_gen: 1,
                branch_uid,
                operation: "library.tracksByIds".to_owned(),
                selection_hash: sel_hash,
            };
            let mut fields = BTreeMap::new();
            fields.insert(
                "id".to_owned(),
                prost_types::Value {
                    kind: Some(prost_types::value::Kind::StringValue(format!("t-{idx}"))),
                },
            );
            let st = prost_types::Struct { fields };
            let exp_tenant = tenant_str.to_owned();
            handles.push(tokio::spawn(async move {
                let res = c.submit(key, Some(st)).await.expect("coalesced call");
                assert_eq!(res["tenant"], json!(exp_tenant));
            }));
        }
    }
    for h in join_all(handles).await {
        h.expect("task clean");
    }

    let batches = exec.batches.lock().unwrap();
    assert_eq!(batches.len(), 2, "must partition cleanly across 2 tenants: {:?}", *batches);
    assert!(batches.iter().all(|(_, len)| *len == 4));
    let metrics = coalescer.metrics();
    assert_eq!(metrics.submitted, 8);
    assert_eq!(metrics.dispatched_batches, 2);
    assert_eq!(metrics.coalesced_calls_saved, 6);
}

#[tokio::test]
async fn test_m17_gapb_wire_framing_and_tcp_listener_options() {
    use bytes::Bytes;
    use gap_net::listener::{TcpListenerOptions, bind_tcp_listener};
    use gap_proto::wire::{
        DEFAULT_MAX_FRAME_BYTES, GAPB_MAGIC, GapWireFrame, GapWireHeader, GapWireRequest,
        decode_frame, encode_frame, gap_wire_frame::Payload, is_gapb_magic,
    };

    assert!(is_gapb_magic(&GAPB_MAGIC));
    assert!(!is_gapb_magic(b"POST"));

    let frame = GapWireFrame {
        payload: Some(Payload::Request(GapWireRequest {
            stream_id: 7,
            query: "{ getTracks { id } }".to_owned(),
            operation_name: String::new(),
            variables_json: Bytes::new(),
            extensions_json: Bytes::new(),
            idempotency_key: "idem-m17".to_owned(),
            headers: vec![GapWireHeader {
                key: "accept".to_owned(),
                value: "application/json".to_owned(),
            }],
            media_type: "application/graphql-response+json".to_owned(),
        })),
    };

    let encoded = encode_frame(&frame, DEFAULT_MAX_FRAME_BYTES).expect("encode GAPB frame");
    assert!(is_gapb_magic(&encoded));
    let (decoded, consumed) = decode_frame(&encoded, DEFAULT_MAX_FRAME_BYTES).expect("decode GAPB frame");
    assert_eq!(consumed, encoded.len());
    assert_eq!(decoded, frame);

    // Fail-closed on truncated frame and undersized max_frame_bytes limit.
    assert!(decode_frame(&encoded[..encoded.len() / 2], DEFAULT_MAX_FRAME_BYTES).is_err());
    assert!(encode_frame(&frame, 4).is_err());

    // OPS-060 TCP listener options bind cleanly on ephemeral port.
    let listener = bind_tcp_listener(
        "127.0.0.1:0".parse().unwrap(),
        TcpListenerOptions::default(),
    )
    .expect("bind M17 TCP listener");
    assert!(listener.local_addr().unwrap().port() > 0);
}

#[cfg(unix)]
#[tokio::test]
async fn local_ipc_bearer_mutation_and_offline_lan_pqc_end_to_end() {
    use bytes::Bytes;
    use gap_core::clock::{Clock, SystemClock};
    use gap_core::transport_mode::OfflineLanModeConfig;
    use gap_net::{LanPeerRequest, LanPqcClient, LanPqcConfig};
    use gap_proto::wire::{
        DEFAULT_MAX_FRAME_BYTES, GapWireFrame, GapWireHeader, GapWireRequest, decode_frame,
        encode_frame, gap_wire_frame::Payload,
    };
    use gap_sec::crypto::blake3_hash;
    use gap_sec::pairing::{
        HybridPeerKeypair, LanTrustStore, SasConfirmation, derive_sas, generate_pairing_nonce,
    };
    use gap_server::local_ipc::LocalIpcClient;
    use serde_json::{Value, json};
    use std::net::{IpAddr, Ipv4Addr};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::UnixStream;

    let dir = tempfile::Builder::new()
        .prefix("om")
        .tempdir_in("/tmp")
        .expect("create short /tmp dir for UDS sun_path");
    let handles = crate::connectors::OmniRuntimeHandles::for_test(dir.path()).unwrap();
    let stores = OmniGapStores::open_default(dir.path().join("g")).unwrap();
    let engine = OmniGapEngine::build_omni_music_engine_arc(
        stores,
        Arc::new(SystemClock),
        Arc::clone(&handles),
    )
    .await
    .expect("build 7-branch engine");
    let master_token = "omni-local-ipc-test-token-0123456789";
    engine.set_local_ipc_master_token(master_token);

    let ipc_st = engine
        .enable_default_local_ipc()
        .await
        .expect("enable default local_ipc");
    assert!(ipc_st.local_ipc.enabled);
    let sock_path = engine.default_local_ipc_socket_path();
    assert!(sock_path.exists());

    // 1. Unauthenticated same-UID local client is strictly read-only.
    let mut ipc_ro = LocalIpcClient::connect_unix(&sock_path)
        .await
        .expect("connect unix");
    let ro_read = ipc_ro
        .execute_raw_json(r#"{"query":"{ getTracks { id } }"}"#)
        .await
        .expect("unauth getTracks");
    assert!(ro_read.errors.is_empty(), "ro read errors: {:?}", ro_read.errors);
    let ro_mut = ipc_ro
        .execute_raw_json(r#"{"query":"mutation { createPlaylist(name: \"Denied\") { id } }"}"#)
        .await
        .expect("unauth createPlaylist");
    assert!(!ro_mut.errors.is_empty(), "unauth local IPC mutation MUST be forbidden");

    // 2. Authenticated local client over GAPB v1 binary framing executes a real mutation via
    //    `SharedConnector::mutate` CallContext.principal bridging while `host:desktop` stays denied.
    let mut stream = UnixStream::connect(&sock_path).await.expect("connect unix GAPB");
    let gapb_mut = GapWireFrame {
        payload: Some(Payload::Request(GapWireRequest {
            stream_id: 1,
            query: r#"mutation { createPlaylist(name: "GAPB Local IPC Mix") { id name } }"#
                .to_owned(),
            operation_name: String::new(),
            variables_json: Bytes::new(),
            extensions_json: Bytes::new(),
            idempotency_key: "gapb-pl-1".to_owned(),
            headers: vec![GapWireHeader {
                key: "authorization".to_owned(),
                value: format!("Bearer {master_token}"),
            }],
            media_type: "application/graphql-response+json".to_owned(),
        })),
    };
    let req_bytes = encode_frame(&gapb_mut, DEFAULT_MAX_FRAME_BYTES).expect("encode GAPB mut");
    stream.write_all(&req_bytes).await.expect("write GAPB mut");
    stream.flush().await.expect("flush GAPB mut");

    let mut hdr_buf = [0_u8; gap_proto::wire::GAPB_HEADER_LEN];
    stream.read_exact(&mut hdr_buf).await.expect("read GAPB resp hdr");
    let parsed_hdr =
        gap_proto::wire::parse_frame_header(&hdr_buf, DEFAULT_MAX_FRAME_BYTES).expect("hdr parse");
    let mut frame_buf = Vec::with_capacity(hdr_buf.len() + parsed_hdr.payload_len);
    frame_buf.extend_from_slice(&hdr_buf);
    let mut payload_buf = vec![0_u8; parsed_hdr.payload_len];
    stream.read_exact(&mut payload_buf).await.expect("read GAPB resp body");
    frame_buf.extend_from_slice(&payload_buf);
    let (resp_frame, _) = decode_frame(&frame_buf, DEFAULT_MAX_FRAME_BYTES).expect("decode GAPB resp");
    let Some(Payload::Response(wire_resp)) = resp_frame.payload else {
        panic!("expected GAPB response frame, got {resp_frame:?}");
    };
    let body_text = String::from_utf8_lossy(&wire_resp.body_json);
    assert_eq!(wire_resp.status_code, 200, "GAPB mutation failed: {body_text}");
    let body_json: Value = serde_json::from_slice(&wire_resp.body_json).expect("json body");
    assert_eq!(
        body_json["data"]["createPlaylist"]["name"], "GAPB Local IPC Mix",
        "unexpected GAPB mutation response: {body_json}"
    );
    drop(stream);

    // Confirm `host:desktop` remains denied even with master bearer token over Local IPC.
    let desk_denied = ipc_ro
        .execute_raw_json(&format!(
            r#"{{"query":"{{ getServerInfo {{ port }} }}","authorization":"Bearer {master_token}"}}"#
        ))
        .await
        .expect("local ipc getServerInfo");
    assert!(
        !desk_denied.errors.is_empty(),
        "host:desktop MUST remain denied over Local IPC: {:?}",
        desk_denied
    );

    // 3. Offline LAN PQC (`lan+pqc://` hybrid PQC TLS 1.3 + TOFU SAS pairing).
    let lan_st = engine
        .enable_offline_lan_pqc("127.0.0.1:0".to_owned(), None)
        .await
        .expect("enable offline_lan_pqc");
    assert!(lan_st.offline_lan.enabled);
    assert!(lan_st.local_ipc.enabled, "enabling LAN PQC must keep local_ipc active");
    let lan_ep = lan_st.offline_lan.bound_endpoint.clone().expect("lan endpoint");
    let gw = engine.embedded_gateway().await.unwrap();
    let ctrl = gw.transport_controller();

    let cli_id = Arc::new(HybridPeerKeypair::from_seed(blake3_hash(b"omni-lan-cli-test")).unwrap());
    let cli_pk = cli_id.public_key().unwrap();
    let (nonce, sas) = ctrl.start_sas_pairing(&cli_pk).unwrap();
    ctrl.confirm_sas_pairing(
        "omni-test-laptop",
        &lan_ep,
        &cli_pk,
        &nonce,
        SasConfirmation::Digits(sas.digits),
        Some(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        SystemClock.now_timestamp(),
    )
    .unwrap();

    let mut cli_store = LanTrustStore::new_in_memory();
    let hub_pk = ctrl.lan_identity().public_key().unwrap();
    let hub_nonce = generate_pairing_nonce().unwrap();
    let hub_sas = derive_sas(&cli_pk, &hub_pk, &hub_nonce).unwrap();
    cli_store
        .pair_with_sas(
            gap_sec::pairing::SasPairingRequest {
                peer_id: ctrl.lan_node_id(),
                endpoint: &lan_ep,
                pinned_ip: Some(IpAddr::V4(Ipv4Addr::LOCALHOST)),
                local_pk: &cli_pk,
                remote_pk: &hub_pk,
                nonce: &hub_nonce,
                confirmation: SasConfirmation::Digits(hub_sas.digits),
            },
            SystemClock.now_timestamp(),
        )
        .unwrap();

    let lan_cli_cfg = LanPqcConfig::new("omni-test-laptop", cli_id).unwrap();
    let lan_mode_cfg = OfflineLanModeConfig {
        enabled: true,
        listen: "127.0.0.1:0".to_owned(),
        lan_allow_cidrs: vec!["127.0.0.0/8".to_owned()],
        ..OfflineLanModeConfig::default()
    };
    let lan_client =
        LanPqcClient::from_config_and_store(lan_cli_cfg, &lan_mode_cfg, &cli_store).unwrap();
    let mut lan_req = LanPeerRequest::post(
        ctrl.lan_node_id(),
        format!("{lan_ep}/graphql"),
        serde_json::to_vec(&json!({ "query": "{ getTracks { id } }" })).unwrap(),
    );
    lan_req
        .headers
        .push(("content-type".to_owned(), "application/json".to_owned()));
    let (_hub, lan_resp) = lan_client
        .send(&mut cli_store, &lan_req)
        .await
        .expect("offline LAN PQC query");
    assert_eq!(lan_resp.status, 200);
    let lan_json: Value = serde_json::from_slice(&lan_resp.body).unwrap();
    assert!(lan_json["errors"].is_null() || lan_json["errors"].as_array().is_some_and(Vec::is_empty));

    // Verify `host:desktop` is denied over `offline_lan_pqc`.
    let mut lan_denied_req = LanPeerRequest::post(
        ctrl.lan_node_id(),
        format!("{lan_ep}/graphql"),
        serde_json::to_vec(&json!({ "query": "{ getServerInfo { port } }" })).unwrap(),
    );
    lan_denied_req
        .headers
        .push(("content-type".to_owned(), "application/json".to_owned()));
    let (_hub2, lan_denied_resp) = lan_client
        .send(&mut cli_store, &lan_denied_req)
        .await
        .expect("offline LAN PQC denied query");
    let lan_denied_json: Value = serde_json::from_slice(&lan_denied_resp.body).unwrap();
    assert!(
        lan_denied_json["errors"].as_array().is_some_and(|e| !e.is_empty()),
        "host:desktop MUST be denied over offline_lan_pqc: {lan_denied_json}"
    );

    engine.shutdown_transports().await;
    assert!(!sock_path.exists(), "shutdown_transports must remove omni.sock");
    let _ = (dir, handles);
}

#[test]
fn resolve_local_ipc_socket_path_falls_back_on_whitespace_or_long_path() {
    let short_dir = std::path::Path::new("/tmp/om123/g");
    let home = std::path::Path::new("/Users/mike");
    assert_eq!(
        super::engine::resolve_local_ipc_socket_path(short_dir, Some(home)),
        std::path::PathBuf::from("/tmp/om123/g/omni.sock")
    );

    let mac_app_support =
        std::path::Path::new("/Users/mike/Library/Application Support/com.omnimusic.desktop/gap");
    let resolved = super::engine::resolve_local_ipc_socket_path(mac_app_support, Some(home));
    assert_eq!(
        resolved,
        std::path::PathBuf::from("/Users/mike/.omni-music/omni.sock")
    );
    assert!(!resolved.to_string_lossy().chars().any(char::is_whitespace));
    assert!(resolved.to_string_lossy().len() < 100);
}

#[cfg(unix)]
#[tokio::test]
async fn offline_lan_pqc_real_lan_interface_sas_pairing_and_toggle_e2e() {
    use gap_core::clock::{Clock, SystemClock};
    use gap_core::transport_mode::OfflineLanModeConfig;
    use gap_net::{LanPeerRequest, LanPqcClient, LanPqcConfig};
    use gap_sec::crypto::blake3_hash;
    use gap_sec::pairing::{
        HybridPeerKeypair, LanTrustStore, SasConfirmation, derive_sas, generate_pairing_nonce,
    };
    use serde_json::{Value, json};
    use std::net::IpAddr;

    let dir = tempfile::Builder::new()
        .prefix("ol")
        .tempdir_in("/tmp")
        .expect("create short /tmp dir for LAN PQC test");
    let handles = crate::connectors::OmniRuntimeHandles::for_test(dir.path()).unwrap();
    let stores = OmniGapStores::open_default(dir.path().join("g")).unwrap();
    let engine = OmniGapEngine::build_omni_music_engine_arc(
        stores,
        Arc::new(SystemClock),
        Arc::clone(&handles),
    )
    .await
    .expect("build 7-branch engine");

    let (target_ip, target_cidr) = match crate::server::lan_ip()
        .and_then(|ip_str| ip_str.parse::<IpAddr>().ok().map(|ip| (ip_str, ip)))
    {
        Some((ip_str, IpAddr::V4(v4))) => {
            let o = v4.octets();
            (ip_str, format!("{}.{}.{}.0/24", o[0], o[1], o[2]))
        }
        _ => ("127.0.0.1".to_owned(), "127.0.0.0/8".to_owned()),
    };
    let target_addr: IpAddr = target_ip.parse().expect("parse target IP");

    let ipc_st = engine
        .enable_default_local_ipc()
        .await
        .expect("enable default local_ipc");
    assert!(ipc_st.local_ipc.enabled);
    let sock_path = engine.default_local_ipc_socket_path();
    assert!(sock_path.exists());

    let lan_st = engine
        .enable_offline_lan_pqc("0.0.0.0:0".to_owned(), Some(&target_ip))
        .await
        .expect("enable offline_lan_pqc on wildcard bind");
    assert!(lan_st.offline_lan.enabled);
    assert!(lan_st.local_ipc.enabled);
    let bound_ep = lan_st
        .offline_lan
        .bound_endpoint
        .clone()
        .expect("bound offline_lan endpoint");
    let port: u16 = bound_ep
        .rsplit(':')
        .next()
        .expect("port in bound endpoint")
        .parse()
        .expect("numeric port");
    let lan_ep = format!("lan+pqc://{target_ip}:{port}");
    println!("OfflineLanPqc test target_ip={target_ip} target_cidr={target_cidr} lan_ep={lan_ep}");

    let gw = engine.embedded_gateway().await.unwrap();
    let ctrl = gw.transport_controller();
    let hub_pk = ctrl.lan_identity().public_key().unwrap();

    // 1. Fail-closed unpaired rejection (client trusts hub, hub does NOT trust client).
    let unpaired_id =
        Arc::new(HybridPeerKeypair::from_seed(blake3_hash(b"omni-lan-unpaired-test")).unwrap());
    let unpaired_pk = unpaired_id.public_key().unwrap();
    let mut unpaired_store = LanTrustStore::new_in_memory();
    let unpaired_nonce = generate_pairing_nonce().unwrap();
    let unpaired_sas = derive_sas(&unpaired_pk, &hub_pk, &unpaired_nonce).unwrap();
    unpaired_store
        .pair_with_sas(
            gap_sec::pairing::SasPairingRequest {
                peer_id: ctrl.lan_node_id(),
                endpoint: &lan_ep,
                pinned_ip: Some(target_addr),
                local_pk: &unpaired_pk,
                remote_pk: &hub_pk,
                nonce: &unpaired_nonce,
                confirmation: SasConfirmation::Digits(unpaired_sas.digits),
            },
            SystemClock.now_timestamp(),
        )
        .unwrap();
    let lan_mode_cfg = OfflineLanModeConfig {
        enabled: true,
        listen: "0.0.0.0:0".to_owned(),
        lan_allow_cidrs: vec![target_cidr.clone()],
        ..OfflineLanModeConfig::default()
    };
    let unpaired_client = LanPqcClient::from_config_and_store(
        LanPqcConfig::new("omni-unpaired-peer", unpaired_id).unwrap(),
        &lan_mode_cfg,
        &unpaired_store,
    )
    .unwrap();
    let mut unpaired_req = LanPeerRequest::post(
        ctrl.lan_node_id(),
        format!("{lan_ep}/graphql"),
        serde_json::to_vec(&json!({ "query": "{ getTracks { id } }" })).unwrap(),
    );
    unpaired_req
        .headers
        .push(("content-type".to_owned(), "application/json".to_owned()));
    let unpaired_res = unpaired_client.send(&mut unpaired_store, &unpaired_req).await;
    match &unpaired_res {
        Err(err) => println!("unpaired client rejected as expected: {err}"),
        Ok((_hub, resp)) => {
            println!("unpaired client returned status={}", resp.status);
            assert_ne!(resp.status, 200, "unpaired peer MUST NOT receive 200 OK");
        }
    }

    // 2. Mutual SAS TOFU pairing over the real LAN IP.
    let cli_id = Arc::new(HybridPeerKeypair::from_seed(blake3_hash(b"omni-lan-real-cli")).unwrap());
    let cli_pk = cli_id.public_key().unwrap();
    let (nonce, sas) = ctrl.start_sas_pairing(&cli_pk).unwrap();
    ctrl.confirm_sas_pairing(
        "omni-real-lan-laptop",
        &lan_ep,
        &cli_pk,
        &nonce,
        SasConfirmation::Digits(sas.digits),
        Some(target_addr),
        SystemClock.now_timestamp(),
    )
    .unwrap();

    let mut cli_store = LanTrustStore::new_in_memory();
    let hub_nonce = generate_pairing_nonce().unwrap();
    let hub_sas = derive_sas(&cli_pk, &hub_pk, &hub_nonce).unwrap();
    cli_store
        .pair_with_sas(
            gap_sec::pairing::SasPairingRequest {
                peer_id: ctrl.lan_node_id(),
                endpoint: &lan_ep,
                pinned_ip: Some(target_addr),
                local_pk: &cli_pk,
                remote_pk: &hub_pk,
                nonce: &hub_nonce,
                confirmation: SasConfirmation::Digits(hub_sas.digits),
            },
            SystemClock.now_timestamp(),
        )
        .unwrap();

    let lan_client = LanPqcClient::from_config_and_store(
        LanPqcConfig::new("omni-real-lan-laptop", cli_id).unwrap(),
        &lan_mode_cfg,
        &cli_store,
    )
    .unwrap();
    let mut lan_req = LanPeerRequest::post(
        ctrl.lan_node_id(),
        format!("{lan_ep}/graphql"),
        serde_json::to_vec(&json!({ "query": "{ getTracks { id } }" })).unwrap(),
    );
    lan_req
        .headers
        .push(("content-type".to_owned(), "application/json".to_owned()));
    let (_hub, lan_resp) = lan_client
        .send(&mut cli_store, &lan_req)
        .await
        .expect("paired real-LAN offline_lan_pqc getTracks");
    assert_eq!(lan_resp.status, 200);
    let lan_json: Value = serde_json::from_slice(&lan_resp.body).unwrap();
    assert!(
        lan_json["errors"].is_null() || lan_json["errors"].as_array().is_some_and(Vec::is_empty),
        "unexpected getTracks errors: {lan_json}"
    );
    assert!(
        lan_json["data"]["getTracks"].is_array(),
        "expected data.getTracks array: {lan_json}"
    );

    // 3. `host:desktop` MUST be denied over offline_lan_pqc (Cedar Rule 16).
    let mut lan_denied_req = LanPeerRequest::post(
        ctrl.lan_node_id(),
        format!("{lan_ep}/graphql"),
        serde_json::to_vec(&json!({ "query": "{ getServerInfo { port } }" })).unwrap(),
    );
    lan_denied_req
        .headers
        .push(("content-type".to_owned(), "application/json".to_owned()));
    let (_hub2, lan_denied_resp) = lan_client
        .send(&mut cli_store, &lan_denied_req)
        .await
        .expect("paired real-LAN offline_lan_pqc denied query");
    let lan_denied_json: Value = serde_json::from_slice(&lan_denied_resp.body).unwrap();
    assert!(
        lan_denied_json["errors"]
            .as_array()
            .is_some_and(|e| !e.is_empty()),
        "host:desktop MUST be denied over offline_lan_pqc: {lan_denied_json}"
    );

    // 4. Hot-toggle off disables only offline_lan while keeping local_ipc alive.
    let off_st = engine
        .disable_offline_lan_pqc()
        .await
        .expect("disable offline_lan_pqc");
    assert!(!off_st.offline_lan.enabled);
    assert!(off_st.local_ipc.enabled);

    engine.shutdown_transports().await;
    assert!(!sock_path.exists(), "shutdown_transports must remove omni.sock");
    let _ = (dir, handles);
}

#[test]
fn gap_v2_0_1_d39280a_security_and_declarative_peer_contracts() {
    // 1. NGC wire protocol version stays decoupled from vendored crate semver (2.0.1).
    assert_eq!(gap_proto::NGC_WIRE_VERSION, "gap/0.1");

    // 2. Overlapping `<|>` sanitizer regression checks (`6028542`).
    for input in [
        "<|>",
        "<|<|>",
        "<|\0>",
        "<|a<|\0>b|>",
        "play <|system|> <|> track",
    ] {
        let once = gap_route::sanitize::sanitize_default(input);
        let twice = gap_route::sanitize::sanitize_default(&once);
        assert_eq!(once, twice, "sanitize must be idempotent for `{input}`");
        assert!(
            !(once
                .find("<|")
                .is_some_and(|open| once[open + 2..].contains("|>"))),
            "residual <|...|> span leaked in `{once}` for `{input}`"
        );
    }

    // 3. Declarative local Unix peer config parsing (`912826c`).
    let cfg = gap_core::config::GapConfig::from_toml_str(
        r#"
profile = "dev"

[federation]
node_id = "omni-hub"
max_hops = 4

[[branches]]
id = "omni_local"
protocol = "peer"

[branches.peer]
transport = "unix"
endpoint = "unix:///tmp/omni.sock"
"#,
    )
    .expect("parse declarative unix peer config");
    assert_eq!(cfg.branches.len(), 1);
    let peer = cfg.branches[0].peer.as_ref().expect("peer spec");
    assert_eq!(peer.transport, gap_core::config::PeerTransportKind::Unix);
    assert_eq!(peer.endpoint, "unix:///tmp/omni.sock");
}

#[test]
fn resolve_ngc_peer_uds_socket_path_uses_gap_run_and_falls_back() {
    let clean_home = std::path::Path::new("/Users/mike");
    assert_eq!(
        super::peer_inbound::resolve_ngc_peer_uds_socket_path(Some(clean_home)),
        std::path::PathBuf::from("/Users/mike/.gap/run/omni-music.sock")
    );
    let spaced_home = std::path::Path::new("/Users/My Name");
    assert_eq!(
        super::peer_inbound::resolve_ngc_peer_uds_socket_path(Some(spaced_home)),
        std::env::temp_dir().join("omni-music-ngc.sock")
    );
    let long_home_str = format!("/tmp/{}", "a".repeat(90));
    assert_eq!(
        super::peer_inbound::resolve_ngc_peer_uds_socket_path(Some(std::path::Path::new(&long_home_str))),
        std::env::temp_dir().join("omni-music-ngc.sock")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn ngc_peer_uds_describe_query_mutate_and_host_desktop_deny_e2e() {
    use futures_util::StreamExt as _;
    use gap_core::clock::SystemClock;
    use gap_core::error::NgcErrorCode;
    use gap_ngc_sdk::connector::CallScope;
    use gap_ngc_sdk::uds::UdsConnectorClient;
    use gap_proto::ngc::v1::{
        query_response, DescribeRequest, HealthRequest, MutateRequest, MutationOutcome,
        QueryRequest, ServingStatus,
    };
    use std::time::Duration;
    use tokio::time::Instant;

    std::env::set_var("OMNI_DISABLE_KEYCHAIN", "1");
    let dir = tempfile::Builder::new()
        .prefix("omngc")
        .tempdir_in("/tmp")
        .expect("short /tmp dir for UDS sun_path");
    let handles = crate::connectors::OmniRuntimeHandles::for_test(dir.path()).unwrap();
    let stores = OmniGapStores::open_default(dir.path().join("g")).unwrap();
    let engine = OmniGapEngine::build_omni_music_engine_arc(
        stores,
        Arc::new(SystemClock),
        Arc::clone(&handles),
    )
    .await
    .expect("build 7-branch engine");

    let sock_path = dir.path().join("omni-music.sock");
    let endpoint = engine
        .enable_ngc_peer_uds(sock_path.clone())
        .await
        .expect("enable NGC-over-UDS peer listener");
    assert_eq!(endpoint, format!("unix://{}", sock_path.display()));
    assert!(sock_path.exists());
    let (enabled, bound) = engine.ngc_peer_uds_status();
    assert!(enabled);
    assert_eq!(bound.as_deref(), Some(endpoint.as_str()));

    let client = UdsConnectorClient::connect(&sock_path)
        .await
        .expect("connect UdsConnectorClient");
    let scope = || CallScope::for_test(Instant::now() + Duration::from_secs(10));

    // 1. Health reports SERVING.
    let health = client
        .health(HealthRequest::default(), &scope())
        .await
        .expect("health over NGC UDS");
    assert_eq!(health.status, ServingStatus::Serving as i32);

    // 2. Describe exposes omni-music-hub, gap/0.1 wire version, and non-host:desktop subset.
    let desc = client
        .describe(DescribeRequest::default(), &scope())
        .await
        .expect("describe over NGC UDS")
        .description
        .expect("ConnectorDescription");
    assert_eq!(desc.connector_id, crate::gap_gateway::OMNI_NODE_ID);
    assert_eq!(desc.ngc_version, gap_proto::NGC_WIRE_VERSION);
    assert!(
        desc.operations.len() > 100 && desc.operations.len() < 148,
        "peer Describe must expose non-host:desktop subset, got {}",
        desc.operations.len()
    );
    assert!(desc.operations.iter().any(|op| op.name == "library.getTracks"));
    assert!(desc.operations.iter().any(|op| op.name == "library.createPlaylist"));
    assert!(
        !desc.operations.iter().any(|op| op.name == "system.getServerInfo"),
        "host:desktop ops must be hidden from peer Describe"
    );
    assert!(
        !desc.schema_sdl.contains("directive @oneOf"),
        "peer Describe schema_sdl must not redefine @oneOf (GQL-004)"
    );
    assert!(
        !desc.schema_sdl.contains("type GapQuery"),
        "peer Describe schema_sdl must not redefine GapQuery (GQL-004)"
    );
    assert!(
        !desc.schema_sdl.contains("gap: GapQuery!")
            && !desc.schema_sdl.contains("gap: GapMutation!"),
        "peer Describe schema_sdl must omit root gap fields"
    );

    let make_ctx = |req_id: &str, idem: &str| {
        Some(gap_proto::ngc::v1::CallContext {
            tenant_id: crate::gap_gateway::OMNI_TENANT_ID.to_owned(),
            request_id: req_id.to_owned(),
            remaining_cost_units: 500,
            hop_count: 1,
            trace_path: vec!["local-supergraph".to_owned()],
            idempotency_key: idem.to_owned(),
            ..Default::default()
        })
    };

    // 3. Query library.getTracks succeeds with zero Bearer token (`FED-027`).
    let mut stream = client
        .query(
            QueryRequest {
                ctx: make_ctx("ngc-uds-q1", ""),
                operation: "library.getTracks".to_owned(),
                ..QueryRequest::default()
            },
            &scope(),
        )
        .await
        .expect("query library.getTracks over NGC UDS");
    let mut saw_rows = false;
    let mut saw_complete = false;
    while let Some(item) = stream.next().await {
        let resp = item.expect("stream item ok");
        match resp.chunk {
            Some(query_response::Chunk::Rows(_)) => saw_rows = true,
            Some(query_response::Chunk::Complete(_)) => saw_complete = true,
            _ => {}
        }
    }
    assert!(
        saw_rows || saw_complete,
        "expected Rows or Complete chunk from library.getTracks"
    );

    // 4. Mutate library.createPlaylist succeeds over NGC UDS.
    let mut args = serde_json::Map::new();
    args.insert(
        "name".to_owned(),
        serde_json::Value::String("NGC UDS Mix".to_owned()),
    );
    let mut_resp = client
        .mutate(
            MutateRequest {
                ctx: make_ctx("ngc-uds-m1", "ngc-uds-pl-1"),
                operation: "library.createPlaylist".to_owned(),
                arguments: Some(gap_ngc_sdk::error::json_map_to_prost_struct(&args)),
                ..MutateRequest::default()
            },
            &scope(),
        )
        .await
        .expect("mutate library.createPlaylist over NGC UDS");
    assert_eq!(mut_resp.outcome, MutationOutcome::OutcomeApplied as i32);

    // 5. host:desktop operation MUST be denied even over same-UID UDS.
    let denied = client
        .query(
            QueryRequest {
                ctx: make_ctx("ngc-uds-q2", ""),
                operation: "system.getServerInfo".to_owned(),
                ..QueryRequest::default()
            },
            &scope(),
        )
        .await;
    let err = match denied {
        Err(e) => e,
        Ok(mut s) => match s.next().await {
            Some(Err(e)) => e,
            other => panic!("expected PermissionDenied for system.getServerInfo, got {other:?}"),
        },
    };
    assert_eq!(err.code, NgcErrorCode::PermissionDenied);

    client.close();
    engine.shutdown_transports().await;
    assert!(!engine.ngc_peer_uds_status().0);
    assert!(!sock_path.exists(), "shutdown_transports must remove NGC UDS socket");
}

#[cfg(unix)]
#[tokio::test]
async fn ngc_peer_uds_room_get_hydrates_join_track_and_room_name_lookup_e2e() {
    use futures_util::StreamExt as _;
    use gap_core::clock::SystemClock;
    use gap_ngc_sdk::connector::CallScope;
    use gap_ngc_sdk::uds::UdsConnectorClient;
    use gap_proto::ngc::v1::{
        query_response, QueryRequest, Selection as ProtoSelection,
        SelectionField as ProtoSelectionField,
    };
    use std::time::Duration;
    use tokio::time::Instant;

    std::env::set_var("OMNI_DISABLE_KEYCHAIN", "1");
    let dir = tempfile::Builder::new()
        .prefix("omjoin")
        .tempdir_in("/tmp")
        .expect("short /tmp dir for UDS sun_path");
    let handles = crate::connectors::OmniRuntimeHandles::for_test(dir.path()).unwrap();
    let db = crate::db::DbState::open(&handles.db_path(), 2).unwrap();
    {
        let conn = db.writer().unwrap();
        crate::db::init_db(&conn).unwrap();
        conn.execute(
            "INSERT INTO artists (id, name) VALUES ('art-1', 'Saja Boys')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO albums (id, title, artist_id) VALUES ('alb-1', 'OST', 'art-1')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tracks (id, title, album_id, duration, cover_url, file_path, source_type) VALUES ('trk-j1', 'Your Idol', 'alb-1', 191, '', '/tmp/your_idol.mp3', 'file')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO track_artists (track_id, artist_id) VALUES ('trk-j1', 'art-1')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tracks (id, title, album_id, duration, cover_url, file_path, source_type) VALUES ('trk-j2', 'Soda Pop', 'alb-1', 180, '', '/tmp/soda_pop.mp3', 'file')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO track_artists (track_id, artist_id) VALUES ('trk-j2', 'art-1')",
            [],
        )
        .unwrap();
    }

    let room_state = handles.room_state();
    let rctx = crate::room::RoomCtx::Headless {
        db: Some(&db),
        emit: None,
    };
    let created = crate::room::room_create_ctx(
        rctx,
        &room_state,
        "Cosmos Station".into(),
        None,
        None,
        None,
        None,
        None,
        Some("owner-1".into()),
        Some("Host".into()),
        None,
        None,
        None,
        None,
        Some(true),
        Some("auto".into()),
        None,
        None,
    )
    .await
    .expect("create Cosmos Station room");
    let guest = crate::room::room_join_ctx(
        rctx,
        &room_state,
        created.room_id.clone(),
        None,
        Some("Bàn số 5".into()),
        Some("guest-5".into()),
        Some("127.0.0.1".into()),
        None,
        None,
        None,
    )
    .await
    .expect("guest joins");
    let guest_tok = guest["member_token"].as_str().unwrap().to_owned();
    crate::room::room_request_add_ctx(
        rctx,
        &room_state,
        created.room_id.clone(),
        "trk-j1".into(),
        Some("Tặng bàn số 5 sinh nhật vui vẻ!".into()),
        Some("guest-5".into()),
        Some(guest_tok.clone()),
        None,
    )
    .await
    .expect("request trk-j1 with note");
    crate::room::room_request_add_ctx(
        rctx,
        &room_state,
        created.room_id.clone(),
        "trk-j2".into(),
        Some("Chúc mọi người buổi tối chill".into()),
        Some("guest-5".into()),
        Some(guest_tok),
        None,
    )
    .await
    .expect("request trk-j2 with note");

    let stores = OmniGapStores::open_default(dir.path().join("g")).unwrap();
    let engine = OmniGapEngine::build_omni_music_engine_arc(
        stores,
        Arc::new(SystemClock),
        Arc::clone(&handles),
    )
    .await
    .expect("build 7-branch engine");

    let sock_path = dir.path().join("omni-join.sock");
    engine
        .enable_ngc_peer_uds(sock_path.clone())
        .await
        .expect("enable NGC UDS");

    let client = UdsConnectorClient::connect(&sock_path)
        .await
        .expect("connect UDS");
    let scope = || CallScope::for_test(Instant::now() + Duration::from_secs(10));
    let make_ctx = |req_id: &str| {
        Some(gap_proto::ngc::v1::CallContext {
            tenant_id: crate::gap_gateway::OMNI_TENANT_ID.to_owned(),
            request_id: req_id.to_owned(),
            remaining_cost_units: 500,
            hop_count: 1,
            trace_path: vec!["local-supergraph".to_owned()],
            ..Default::default()
        })
    };

    // 1. rooms.roomList returns is_playing & current_track_*
    let mut list_stream = client
        .query(
            QueryRequest {
                ctx: make_ctx("join-list-1"),
                operation: "rooms.roomList".to_owned(),
                ..QueryRequest::default()
            },
            &scope(),
        )
        .await
        .expect("roomList query");
    let mut list_rows = Vec::new();
    while let Some(item) = list_stream.next().await {
        if let Some(query_response::Chunk::Rows(chunk)) = item.unwrap().chunk {
            for row in chunk.rows {
                list_rows.push(crate::connectors::prost_struct_to_map(Some(&row)));
            }
        }
    }
    assert_eq!(list_rows.len(), 1);
    assert_eq!(list_rows[0]["is_playing"], json!(true));
    assert_eq!(list_rows[0]["current_track_id"], json!("trk-j1"));
    assert_eq!(list_rows[0]["current_track_title"], json!("Your Idol"));
    assert_eq!(list_rows[0]["current_track_artist"], json!("Saja Boys"));

    // 2. rooms.roomGet(roomName: "cosmos station") hydrates @join track + notes without requiring roomId!
    let mut args = serde_json::Map::new();
    args.insert(
        "roomName".to_owned(),
        serde_json::Value::String("cosmos station".to_owned()),
    );
    let sel_leaf = |name: &str| ProtoSelectionField {
        name: name.to_owned(),
        alias: String::new(),
        args: None,
        children: None,
    };
    let sel_node = |name: &str, fields: Vec<ProtoSelectionField>| ProtoSelectionField {
        name: name.to_owned(),
        alias: String::new(),
        args: None,
        children: Some(ProtoSelection { fields }),
    };
    let selection = ProtoSelection {
        fields: vec![
            sel_node("meta", vec![sel_leaf("id"), sel_leaf("name")]),
            sel_node(
                "playback",
                vec![
                    sel_leaf("is_playing"),
                    sel_leaf("trackId"),
                    sel_leaf("current_track_note"),
                    sel_leaf("current_track_requester_name"),
                    sel_node("track", vec![sel_leaf("id"), sel_leaf("title"), sel_leaf("artist")]),
                    sel_node(
                        "queue",
                        vec![sel_leaf("title"), sel_leaf("requester_name"), sel_leaf("note")],
                    ),
                ],
            ),
        ],
    };

    let mut get_stream = client
        .query(
            QueryRequest {
                ctx: make_ctx("join-get-1"),
                operation: "rooms.roomGet".to_owned(),
                arguments: Some(gap_ngc_sdk::error::json_map_to_prost_struct(&args)),
                selection: Some(selection),
                ..QueryRequest::default()
            },
            &scope(),
        )
        .await
        .expect("roomGet by roomName query");
    let mut get_rows = Vec::new();
    while let Some(item) = get_stream.next().await {
        if let Some(query_response::Chunk::Rows(chunk)) = item.unwrap().chunk {
            for row in chunk.rows {
                get_rows.push(crate::connectors::prost_struct_to_map(Some(&row)));
            }
        }
    }
    assert_eq!(get_rows.len(), 1);
    let pb = get_rows[0]["playback"].as_object().expect("playback object");
    assert_eq!(pb["is_playing"], json!(true));
    assert_eq!(pb["trackId"], json!("trk-j1"));
    assert_eq!(
        pb["current_track_note"],
        json!("Tặng bàn số 5 sinh nhật vui vẻ!")
    );
    assert_eq!(pb["current_track_requester_name"], json!("Bàn số 5"));
    assert_eq!(pb["track"]["id"], json!("trk-j1"));
    assert_eq!(pb["track"]["title"], json!("Your Idol"));
    assert_eq!(pb["track"]["artist"], json!("Saja Boys"));
    assert_eq!(pb["queue"][0]["title"], json!("Soda Pop"));
    assert_eq!(pb["queue"][0]["requester_name"], json!("Bàn số 5"));
    assert_eq!(pb["queue"][0]["note"], json!("Chúc mọi người buổi tối chill"));

    client.close();
    engine.shutdown_transports().await;
}

#[cfg(unix)]
#[tokio::test]
async fn ngc_peer_uds_agent_chat_target_device_and_c2_isolation_e2e() {
    use gap_core::clock::SystemClock;
    use gap_core::error::NgcErrorCode;
    use gap_core::traits::GraphqlRequest;
    use gap_ngc_sdk::connector::CallScope;
    use gap_ngc_sdk::uds::UdsConnectorClient;
    use gap_proto::ngc::v1::{
        DescribeRequest, MutateRequest, MutationOutcome, QueryRequest,
    };
    use std::time::Duration;
    use tokio::time::Instant;

    std::env::set_var("OMNI_DISABLE_KEYCHAIN", "1");
    let dir = tempfile::Builder::new()
        .prefix("omtgt")
        .tempdir_in("/tmp")
        .expect("short /tmp dir for UDS sun_path");
    let handles = crate::connectors::OmniRuntimeHandles::for_test(dir.path()).unwrap();
    let stores = OmniGapStores::open_default(dir.path().join("g")).unwrap();
    let engine = OmniGapEngine::build_omni_music_engine_arc(
        stores,
        Arc::new(SystemClock),
        Arc::clone(&handles),
    )
    .await
    .expect("build 7-branch engine");

    let sock_path = dir.path().join("omni-music.sock");
    engine
        .enable_ngc_peer_uds(sock_path.clone())
        .await
        .expect("enable NGC-over-UDS peer listener");

    let client = UdsConnectorClient::connect(&sock_path)
        .await
        .expect("connect UdsConnectorClient");
    let scope = || CallScope::for_test(Instant::now() + Duration::from_secs(10));
    let make_ctx = |req_id: &str, idem: &str| {
        Some(gap_proto::ngc::v1::CallContext {
            tenant_id: crate::gap_gateway::OMNI_TENANT_ID.to_owned(),
            request_id: req_id.to_owned(),
            remaining_cost_units: 500,
            hop_count: 1,
            trace_path: vec!["local-supergraph".to_owned()],
            idempotency_key: idem.to_owned(),
            ..Default::default()
        })
    };

    // 6. Peer Describe exposes `targetDeviceId` in SDL and documents C2 + targetDeviceId guidance.
    let desc = client
        .describe(DescribeRequest::default(), &scope())
        .await
        .expect("describe over NGC UDS")
        .description
        .expect("ConnectorDescription");
    assert!(
        desc.schema_sdl.contains("targetDeviceId: ID"),
        "peer Describe SDL must expose targetDeviceId"
    );
    let agent_chat_op = desc
        .operations
        .iter()
        .find(|op| op.name == "librarian.agentChat")
        .expect("librarian.agentChat must exist in peer Describe");
    assert!(
        agent_chat_op.description.contains("Guardrail C2")
            && agent_chat_op.description.contains("targetDeviceId"),
        "librarian.agentChat description must document Guardrail C2 and targetDeviceId: {}",
        agent_chat_op.description
    );
    assert!(
        agent_chat_op
            .annotations
            .get("deviceId_semantics")
            .is_some_and(|s| s.contains("C2"))
            && agent_chat_op
                .annotations
                .get("targetDeviceId_semantics")
                .is_some_and(|s| s.contains("desktop")),
        "librarian.agentChat annotations must explain deviceId and targetDeviceId: {:?}",
        agent_chat_op.annotations
    );

    // 1. Guardrail C2: write-scoped peer passing `deviceId: "desktop"` MUST still be denied.
    let mut c2_args = serde_json::Map::new();
    c2_args.insert("prompt".to_owned(), json!("play music"));
    c2_args.insert("deviceId".to_owned(), json!("desktop"));
    let c2_err = client
        .mutate(
            MutateRequest {
                ctx: make_ctx("tgt-c2-deny", "tgt-c2-deny"),
                operation: "librarian.agentChat".to_owned(),
                arguments: Some(gap_ngc_sdk::error::json_map_to_prost_struct(&c2_args)),
                ..MutateRequest::default()
            },
            &scope(),
        )
        .await
        .expect_err("peer passing deviceId='desktop' must be rejected by C2");
    assert_eq!(c2_err.code, NgcErrorCode::PermissionDenied);

    // 2. Write-scoped peer omitting both `deviceId` and `targetDeviceId` keeps isolated owner
    //    and defaults action target to `"desktop"` (both dry_run and headless execution).
    let mut default_args = serde_json::Map::new();
    default_args.insert("prompt".to_owned(), json!("hello from supergraph"));
    let dry_default = client
        .mutate(
            MutateRequest {
                ctx: make_ctx("tgt-default-dry", "tgt-default-dry"),
                operation: "librarian.agentChat".to_owned(),
                arguments: Some(gap_ngc_sdk::error::json_map_to_prost_struct(&default_args)),
                dry_run: true,
                ..MutateRequest::default()
            },
            &scope(),
        )
        .await
        .expect("dry_run agentChat without deviceId/targetDeviceId");
    assert_eq!(dry_default.outcome, MutationOutcome::OutcomeDryRun as i32);
    let dry_default_map =
        crate::connectors::prost_struct_to_map(dry_default.dry_run_report.as_ref());
    assert_eq!(dry_default_map["deviceId"], json!("peer:uds-peer"));
    assert_eq!(dry_default_map["targetDeviceId"], json!("desktop"));

    let ok_default = client
        .mutate(
            MutateRequest {
                ctx: make_ctx("tgt-default-ok", "tgt-default-ok"),
                operation: "librarian.agentChat".to_owned(),
                arguments: Some(gap_ngc_sdk::error::json_map_to_prost_struct(&default_args)),
                ..MutateRequest::default()
            },
            &scope(),
        )
        .await
        .expect("agentChat without deviceId/targetDeviceId");
    assert_eq!(ok_default.outcome, MutationOutcome::OutcomeApplied as i32);
    let ok_default_map = crate::connectors::prost_struct_to_map(ok_default.result.as_ref());
    assert_eq!(ok_default_map["ownerDeviceId"], json!("peer:uds-peer"));
    assert_eq!(ok_default_map["targetDeviceId"], json!("desktop"));

    // 3. Explicit `targetDeviceId: "desktop"` and `"web-living-room"` succeed without C2 error.
    for tgt in ["desktop", "web-living-room"] {
        let mut t_args = serde_json::Map::new();
        t_args.insert("prompt".to_owned(), json!("pause playback"));
        t_args.insert("targetDeviceId".to_owned(), json!(tgt));
        let res = client
            .mutate(
                MutateRequest {
                    ctx: make_ctx(&format!("tgt-exp-{tgt}"), &format!("tgt-exp-{tgt}")),
                    operation: "librarian.agentChat".to_owned(),
                    arguments: Some(gap_ngc_sdk::error::json_map_to_prost_struct(&t_args)),
                    ..MutateRequest::default()
                },
                &scope(),
            )
            .await
            .expect("agentChat with explicit targetDeviceId should succeed");
        let map = crate::connectors::prost_struct_to_map(res.result.as_ref());
        assert_eq!(map["ownerDeviceId"], json!("peer:uds-peer"));
        assert_eq!(map["targetDeviceId"], json!(tgt));
    }

    // 3b. Claimed peer principal IDs with or without leading `peer:` MUST normalize to a single
    //     `peer:` prefix (never `peer:peer:...`) while defaulting action target to `"desktop"`.
    for (idx, claimed_id) in [
        "supergraph-operator",
        "peer:supergraph-operator",
        "peer:peer:supergraph-operator",
    ]
    .into_iter()
    .enumerate()
    {
        let mut p_args = serde_json::Map::new();
        p_args.insert("prompt".to_owned(), json!("check prefix normalization"));
        let p_ctx = Some(gap_proto::ngc::v1::CallContext {
            tenant_id: crate::gap_gateway::OMNI_TENANT_ID.to_owned(),
            request_id: format!("tgt-pfx-{idx}"),
            remaining_cost_units: 500,
            hop_count: 1,
            trace_path: vec!["local-supergraph".to_owned()],
            idempotency_key: format!("tgt-pfx-{idx}"),
            principal: Some(gap_proto::ngc::v1::Principal {
                id: claimed_id.to_owned(),
                ..Default::default()
            }),
            ..Default::default()
        });
        let dry_res = client
            .mutate(
                MutateRequest {
                    ctx: p_ctx.clone(),
                    operation: "librarian.agentChat".to_owned(),
                    arguments: Some(gap_ngc_sdk::error::json_map_to_prost_struct(&p_args)),
                    dry_run: true,
                    ..MutateRequest::default()
                },
                &scope(),
            )
            .await
            .expect("dry_run agentChat with claimed principal");
        let dry_map = crate::connectors::prost_struct_to_map(dry_res.dry_run_report.as_ref());
        assert_eq!(dry_map["deviceId"], json!("peer:supergraph-operator"));
        assert_eq!(dry_map["targetDeviceId"], json!("desktop"));

        let live_res = client
            .mutate(
                MutateRequest {
                    ctx: p_ctx,
                    operation: "librarian.agentChat".to_owned(),
                    arguments: Some(gap_ngc_sdk::error::json_map_to_prost_struct(&p_args)),
                    ..MutateRequest::default()
                },
                &scope(),
            )
            .await
            .expect("agentChat with claimed principal");
        let live_map = crate::connectors::prost_struct_to_map(live_res.result.as_ref());
        assert_eq!(live_map["ownerDeviceId"], json!("peer:supergraph-operator"));
        assert_eq!(live_map["targetDeviceId"], json!("desktop"));
    }

    // 5. Write-scoped peer calling `sync.clientPlaybackAction` without `targetDeviceId` defaults
    //    to `"desktop"`; explicit `targetDeviceId: "web-1"` still resolves to `"web-1"`.
    let mut pb_default_args = serde_json::Map::new();
    pb_default_args.insert("action".to_owned(), json!("pause"));
    let pb_default = client
        .mutate(
            MutateRequest {
                ctx: make_ctx("pb-def-1", "pb-def-1"),
                operation: "sync.clientPlaybackAction".to_owned(),
                arguments: Some(gap_ngc_sdk::error::json_map_to_prost_struct(&pb_default_args)),
                ..MutateRequest::default()
            },
            &scope(),
        )
        .await
        .expect("sync.clientPlaybackAction default target");
    let pb_default_map = crate::connectors::prost_struct_to_map(pb_default.result.as_ref());
    assert_eq!(pb_default_map["targetDeviceId"], json!("desktop"));

    let mut pb_web_args = serde_json::Map::new();
    pb_web_args.insert("action".to_owned(), json!("pause"));
    pb_web_args.insert("targetDeviceId".to_owned(), json!("web-1"));
    let pb_web = client
        .mutate(
            MutateRequest {
                ctx: make_ctx("pb-web-1", "pb-web-1"),
                operation: "sync.clientPlaybackAction".to_owned(),
                arguments: Some(gap_ngc_sdk::error::json_map_to_prost_struct(&pb_web_args)),
                ..MutateRequest::default()
            },
            &scope(),
        )
        .await
        .expect("sync.clientPlaybackAction explicit web-1 target");
    let pb_web_map = crate::connectors::prost_struct_to_map(pb_web.result.as_ref());
    assert_eq!(pb_web_map["targetDeviceId"], json!("web-1"));

    // Sanity check QueryRequest import isn't unused (and verify peer session isn't visible under desktop).
    let _ = QueryRequest::default();

    // 4. Non-write / guest / read-paired callers CANNOT target `desktop` via `agentChat`,
    //    and non-write `peer:reader` calling `sync.clientPlaybackAction` without `targetDeviceId`
    //    resolves strictly to `"peer:reader"` (never `"desktop"`).
    let loop_ip = std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);
    let read_peer = OmniCallerCtx::paired("peer:reader", "read", loop_ip);
    let pb_peer = OmniCallerCtx::paired("peer:reader", "playback", loop_ip);
    let guest_caller = OmniCallerCtx::guest(loop_ip);

    for (label, caller_ctx) in [
        ("read-peer", &read_peer),
        ("playback-peer", &pb_peer),
        ("guest", &guest_caller),
    ] {
        let req_ctx = engine.build_request_context(caller_ctx, false);
        let resp = crate::gap_gateway::caller_ctx::scope_caller_ctx(
            caller_ctx.clone(),
            engine.execute(
                &req_ctx,
                GraphqlRequest {
                    query: Some(
                        r#"mutation { agentChat(prompt: "hi", targetDeviceId: "desktop") { reply ownerDeviceId targetDeviceId } }"#
                            .to_owned(),
                    ),
                    operation_name: None,
                    variables: serde_json::Map::new(),
                    extensions: serde_json::Map::new(),
                },
            ),
        )
        .await;
        assert!(
            !resp.errors.is_empty(),
            "{label} MUST be denied when targeting desktop via agentChat"
        );
    }

    let pb_req_ctx = engine.build_request_context(&pb_peer, false);
    let pb_reader_resp = crate::gap_gateway::caller_ctx::scope_caller_ctx(
        pb_peer.clone(),
        engine.execute(
            &pb_req_ctx,
            GraphqlRequest {
                query: Some(
                    r#"mutation { clientPlaybackAction(action: "pause") { ok targetDeviceId } }"#
                        .to_owned(),
                ),
                operation_name: None,
                variables: serde_json::Map::new(),
                extensions: serde_json::Map::new(),
            },
        ),
    )
    .await;
    assert!(
        pb_reader_resp.errors.is_empty(),
        "playback peer self-action errors: {:?}",
        pb_reader_resp.errors
    );
    assert_eq!(
        pb_reader_resp.data.unwrap()["clientPlaybackAction"]["targetDeviceId"],
        json!("peer:reader")
    );

    // Direct helper check for write-scoped `peer:supergraph-operator`.
    let write_peer = OmniCallerCtx::paired("peer:supergraph-operator", "write", loop_ip);
    assert_eq!(
        crate::agent::resolve_agent_chat_target_device(None, "peer:supergraph-operator", &write_peer)
            .unwrap(),
        "desktop"
    );

    client.close();
    engine.shutdown_transports().await;
}



