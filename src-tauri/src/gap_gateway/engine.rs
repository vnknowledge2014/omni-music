//! `OmniGapEngine` (`gap_core::traits::GraphqlEngine` + `DiscoveryService`): wait-free supergraph
//! snapshot (`ArcSwap`), multilingual hybrid index (EN/VI/ZH + `fold_vi_to_ascii`), Cedar authz,
//! and all 5 execution pipelines (Query + Cross-Branch Join, Mutation + Idempotency + Ed25519
//! ApprovalGate + Saga `@compensate` + BLAKE3 Audit + Type Projector, Discovery, Graph Memory,
//! Durable Tasks).

use std::collections::{BTreeMap, BTreeSet};
use std::pin::Pin;
use std::sync::{Arc, RwLock, Weak};
use std::time::Duration;

use apollo_compiler::ast::{self, OperationType};
use apollo_compiler::executable::{Field, Selection, SelectionSet};
use apollo_compiler::schema::{ExtendedType, Type};
use apollo_compiler::validation::Valid;
use apollo_compiler::{ExecutableDocument, Name, Node, Schema};
use arc_swap::ArcSwap;
use bytes::Bytes;
use futures_util::stream::{self, Stream, StreamExt};
use gap_core::clock::Clock;
use gap_core::config::{AdaptiveEngineConfig, OperationMode, Profile};
use gap_core::context::{Principal, PrincipalKind, RequestContext};
use gap_core::cursor::{CursorBinding, CursorKey};
use gap_core::error::{ErrorCode, GapError, GapResult};
use gap_core::ids::{BranchId, BranchUid, TaskId, TenantScope};
use gap_core::joingraph::{JoinEdge, JoinGraph};
use gap_core::snapshot::{
    Endpoint, FieldCoordinate, OpKind, Protocol, SNAPSHOT_FORMAT_VERSION, SideEffectLevel, Snapshot,
    TrustTier,
};
use gap_core::traits::{
    BoxFuture, DiscoveryOutcome, DiscoveryRequest, DiscoveryResolution, DiscoveryService,
    ElementKind, ElementSearch, Embedder, GraphqlEngine, GraphqlRequest, GraphqlResponse, SearchHit,
};
use gap_core::transport_mode::{LocalIpcModeConfig, OfflineLanModeConfig, TransportModesConfig};
use gap_exec::connector_layer::{
    BranchClient, ConnectorRegistry, ConnectorRegistryBuilder, ConnectorRegistryHandle, InProcess,
};
use gap_exec::join::{
    ForeachBatchFetcher, ForeachChunkOutput, JoinErrorMode, JoinExecConfig, execute_foreach_join,
};
use gap_exec::mutate::{
    ApprovalDecisionOutcome, ApprovalGate, ApprovalReplayGuard, DEFAULT_MAX_APPROVAL_TTL_MS,
    MutationExecutionRequest, MutationExecutionResult, MutationPipeline, MutationPipelineConfig,
    MutationTarget, PendingApproval, SdkMutationTarget, canonical_args_hash,
    verify_approval_proof_v2,
};
use gap_exec::saga::{NoopSagaAlertSink, SagaAlertSink, SagaOutcome, SagaRunContext, SagaRunner, SagaStep};
use gap_exec::tasks::{
    GapqlStepRunner, SubmitTaskInput, TaskEngine, TaskEngineConfig, TaskFuture, TaskListFilter,
};
use gap_exec::traverse::{TraverseExecContext, execute_node_lookup, execute_traverse};
use gap_exec::{CostSummary, ExecLayer, ExecRequest, ExecResponse, GapExtensions};
use gap_index::{ElementDoc, HybridElementIndex, HybridIndexConfig};
use gap_ngc_sdk::connector::{BoxStream, CallScope, Connector, NgcResult};
use gap_ngc_sdk::core::ServerConfig;
use gap_ngc_sdk::error::{json_map_to_prost_struct, prost_struct_to_json_map};
use gap_plan::ir::{
    ArgValue, Fetch, JoinCardinality as ExecJoinCardinality, JoinKeyPair as ExecJoinKeyPair, Plan,
    PlanNode, SelectionDirective, SelectionField,
};
use gap_plan::traverse::{
    TraversePlanLimits, validate_and_plan_node_lookup, validate_and_plan_traverse,
};
use gap_plan::{PlanCache, PlanCacheConfig, PlanConfig};
use gap_proto::ngc::v1::{
    ApprovalProof, CallContext, CancelTaskRequest, ConnectorDescription, GetTaskRequest,
    QueryRequest, Selection as ProtoSelection, SelectionField as ProtoSelectionField,
    StartTaskRequest, TaskStatus as ProtoTaskStatus, VariableSet, query_response,
};
use gap_ql::persisted::PersistedOperationId;
use gap_ql::visibility::{
    Visibility, execute_introspection_selections, has_schema_introspection_fields,
    split_introspection_from_operation,
};
use gap_ql::{ValidatedOperation, scrub_gap_error_suggestions, validate_document_with_visibility};
use gap_route::{
    AbstentionReason, BaselineRouter, DecisionBackend, DiscoveryConfig, ResolveConstraints,
    RouteDiscoveryService, RoutingModel, S1AdapterConfig, S1RouterAdapter, SearchRequest,
};
use gap_sec::authn::crypto::{blake3_hash, ct_eq};
use gap_sec::authz::{
    AuthzAction, AuthzContext, CompiledPolicySet, DecisionKind, EquivalenceDecisionBitset,
    FieldClassification, FieldDecisionOutcome, InMemoryDecisionLog, QueryDenyPolicy,
    ResourceAttributes, ResourceEquivalenceIndex, TouchedFieldRef, TouchedPlanSurface,
    authorize_plan_surface,
};
use gap_sec::session_risk::{
    ActionRiskContribution, RULE_OF_TWO_HIGH_RISK_SCORE, SessionRiskConfig, SessionRiskTracker,
};
use gap_sec::vault::{Redactor, SecretString};
use gap_snapshot::{
    BranchInput, CachedSnapshotMetadata, SnapshotBuilder, SnapshotCache, SnapshotCacheConfig,
    SnapshotCacheError, SnapshotCacheMiss, SnapshotCacheSignature, SnapshotCacheSigner,
    SnapshotCacheVerifier, SnapshotHandle, compose,
};
use gap_store::tasks::{
    TaskQueryFilter, TaskRecord, TaskStatus, TaskStore, TaskTransitionRequest,
};
use gap_store::{
    Caller as StoreCaller, ContextStore, EdgeId, EdgeResolution, EdgeType, NewEdge, NewNode, NodeId,
    NodeType, Provenance, ScopeSpec,
};
use gap_server::{EmbeddedGateway, EmbeddedGatewayBuilder, TransportModesStatusSnapshot};
use gap_transport::m8_runtime::{AuthzOutcome, OperationDispatchKind};
use gap_transport::operation::{
    canonical_variables_hash, compute_pre_execution_visibility_hash,
    compute_principal_visibility_hash, transport_origin_label,
};
use gap_transport::response_cache::PreParseFastPathKey;
use gap_transport::{ResponseCache, ResponseCacheConfig, ResponseCacheEntryMeta, ResponseCacheKey};
use serde_json::{Map as JsonMap, Value as JsonValue, json};
use tokio::time::Instant as TokioInstant;
use tokio_util::sync::CancellationToken;

use crate::connectors::OmniRuntimeHandles;
use crate::gap_gateway::a2a_backend::OmniA2aTextAgent;
use crate::gap_gateway::caller_ctx::{
    OMNI_CALLER_CTX, OmniCallerCtx, caller_ctx_from_request, current_caller_ctx, omni_tenant_id,
    sanitize_graphql_inputs, scope_caller_ctx, strip_c1_keys_from_json_value,
};
use crate::gap_gateway::embeddings::{
    PrecomputedOmniEmbeddings, build_bounded_index_from_snapshot, build_env_embedder,
    precompute_snapshot_embeddings,
};
use crate::gap_gateway::engine_extensions::{
    BuiltinPipelineRequest, OmniDelegatedStepClient, OmniPersistedOpStore, ReceiptAttachInput,
    attach_signed_execution_receipt, derive_session_context_id, evaluate_operation_session_risk,
    exec_gap_decide, exec_gap_pipeline, exec_subscription_stream, is_non_gap_task_payload,
    request_wants_execution_receipt,
};
use crate::gap_gateway::s1_transport::{OmniDecisionService, OmniS1Backend};
use crate::gap_gateway::schema_projector::{
    coerce_value_to_graphql_type, project_mutation_result,
};
use crate::gap_gateway::stores::OmniGapStores;
use crate::gap_gateway::visibility::{
    OMNI_AUTO_APPROVE_POLICIES, OMNI_CEDAR_POLICIES, OmniVisibility,
    classification_for_operation, omni_cedar_schema,
};

/// Canonical logical node identifier for this Omni Music GAP hub (`INV-20`).
pub const OMNI_NODE_ID: &str = "omni-music-hub";
/// Maximum peer-to-peer delegation hops accepted by Omni Music (`INV-20`, `DEFAULT_MAX_HOPS = 4`).
pub const OMNI_MAX_HOPS: u8 = gap_core::context::DEFAULT_MAX_HOPS;

const DESTRUCTIVE_AGENT_OPERATIONS: &[&str] = &[
    "deleteTrack",
    "deleteTrackPermanently",
    "deletePlaylist",
    "roomDelete",
    "revokePairedDeviceCmd",
    "clearApiKey",
    "clearAgentMemories",
];

/// Folds Vietnamese accented characters (both precomposed NFC and NFD combining marks) into ASCII
/// equivalents so queries and catalog terms match regardless of diacritic or macOS filename form
/// (`phát nhạc` <-> `phat nhac`).
#[must_use]
pub fn fold_vi_to_ascii(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        // Strip Unicode Combining Diacritical Marks (NFD Vietnamese/Latin accents).
        if ('\u{0300}'..='\u{036F}').contains(&ch) {
            continue;
        }
        let mapped = match ch {
            'à' | 'á' | 'ả' | 'ã' | 'ạ' | 'ă' | 'ằ' | 'ắ' | 'ẳ' | 'ẵ' | 'ặ' | 'â' | 'ầ' | 'ấ'
            | 'ẩ' | 'ẫ' | 'ậ' => 'a',
            'À' | 'Á' | 'Ả' | 'Ã' | 'Ạ' | 'Ă' | 'Ằ' | 'Ắ' | 'Ẳ' | 'Ẵ' | 'Ặ' | 'Â' | 'Ầ' | 'Ấ'
            | 'Ẩ' | 'Ẫ' | 'Ậ' => 'A',
            'đ' => 'd',
            'Đ' => 'D',
            'è' | 'é' | 'ẻ' | 'ẽ' | 'ẹ' | 'ê' | 'ề' | 'ế' | 'ể' | 'ễ' | 'ệ' => 'e',
            'È' | 'É' | 'Ẻ' | 'Ẽ' | 'Ẹ' | 'Ê' | 'Ề' | 'Ế' | 'Ể' | 'Ễ' | 'Ệ' => 'E',
            'ì' | 'í' | 'ỉ' | 'ĩ' | 'ị' => 'i',
            'Ì' | 'Í' | 'Ỉ' | 'Ĩ' | 'Ị' => 'I',
            'ò' | 'ó' | 'ỏ' | 'õ' | 'ọ' | 'ô' | 'ồ' | 'ố' | 'ổ' | 'ỗ' | 'ộ' | 'ơ' | 'ờ' | 'ớ'
            | 'ở' | 'ỡ' | 'ợ' => 'o',
            'Ò' | 'Ó' | 'Ỏ' | 'Õ' | 'Ọ' | 'Ô' | 'Ồ' | 'Ố' | 'Ổ' | 'Ỗ' | 'Ộ' | 'Ơ' | 'Ờ' | 'Ớ'
            | 'Ở' | 'Ỡ' | 'Ợ' => 'O',
            'ù' | 'ú' | 'ủ' | 'ũ' | 'ụ' | 'ư' | 'ừ' | 'ứ' | 'ử' | 'ữ' | 'ự' => 'u',
            'Ù' | 'Ú' | 'Ủ' | 'Ũ' | 'Ụ' | 'Ư' | 'Ừ' | 'Ứ' | 'Ử' | 'Ữ' | 'Ự' => 'U',
            'ỳ' | 'ý' | 'ỷ' | 'ỹ' | 'ỵ' => 'y',
            'Ỳ' | 'Ý' | 'Ỷ' | 'Ỹ' | 'Ỵ' => 'Y',
            other => other,
        };
        out.push(mapped);
    }
    out
}

fn is_cjk_ideograph(ch: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&ch)
        || ('\u{3400}'..='\u{4DBF}').contains(&ch)
        || ('\u{F900}'..='\u{FAFF}').contains(&ch)
}

fn augment_cjk_subtokens(input: &str) -> Option<String> {
    let mut subtokens = Vec::new();
    let mut run: Vec<char> = Vec::new();

    let flush_run = |run: &mut Vec<char>, out: &mut Vec<String>| {
        if run.is_empty() {
            return;
        }
        for &c in run.iter() {
            out.push(c.to_string());
        }
        for pair in run.windows(2) {
            let mut s = String::with_capacity(pair[0].len_utf8() + pair[1].len_utf8());
            s.push(pair[0]);
            s.push(pair[1]);
            out.push(s);
        }
        run.clear();
    };

    for ch in input.chars() {
        if is_cjk_ideograph(ch) {
            run.push(ch);
        } else {
            flush_run(&mut run, &mut subtokens);
        }
    }
    flush_run(&mut run, &mut subtokens);

    if subtokens.is_empty() {
        None
    } else {
        Some(subtokens.join(" "))
    }
}

fn normalize_multilingual_text(input: &str) -> String {
    let mut parts = Vec::with_capacity(3);
    parts.push(input.to_owned());
    let folded = fold_vi_to_ascii(input);
    if folded != input {
        parts.push(folded);
    }
    if let Some(cjk) = augment_cjk_subtokens(input) {
        parts.push(cjk);
    }
    parts.join(" ")
}

/// Multilingual [`ElementSearch`] wrapper over [`HybridElementIndex`] combining original EN/VI/ZH
/// tokens with [`fold_vi_to_ascii`] and CJK bigram/unigram query normalization.
#[derive(Debug, Clone)]
pub struct MultilingualElementSearch {
    index: HybridElementIndex,
}

impl MultilingualElementSearch {
    /// Builds a [`MultilingualElementSearch`] index from branch descriptors in a supergraph snapshot.
    pub fn build_from_snapshot(snapshot: &Snapshot) -> GapResult<Self> {
        let mut docs = Vec::new();
        for branch in snapshot.branches.values() {
            for op in &branch.operations {
                let mut text_parts = vec![
                    branch.id.as_str().to_owned(),
                    op.id.name().to_owned(),
                    branch.synopsis.clone(),
                ];
                let mut examples = Vec::new();
                for ex in &op.examples {
                    if ex.positive {
                        text_parts.push(normalize_multilingual_text(&ex.intent));
                    }
                    if let Some(ref snip) = ex.query_snippet {
                        examples.push(snip.clone());
                    }
                }
                let joined_text = text_parts.join(" ");
                let full_text = normalize_multilingual_text(&joined_text);

                let doc = ElementDoc::new(op.id.as_str(), ElementKind::Operation, op.id.name())
                    .with_tenant(snapshot.tenant_id.clone())
                    .with_branch_uid(branch.uid)
                    .with_operation_id(op.id.clone())
                    .with_path(format!(
                        "{}.{}.{}",
                        root_type_for_op_kind(op.kind),
                        branch.id.as_str(),
                        op.id.name()
                    ))
                    .with_text(full_text)
                    .with_examples(examples);
                docs.push(doc);
            }
        }

        let index = HybridElementIndex::build(docs, HybridIndexConfig::default())?;
        Ok(Self { index })
    }
}

impl ElementSearch for MultilingualElementSearch {
    fn embedding_model_id(&self) -> Option<&str> {
        None
    }

    fn element_count(&self) -> usize {
        self.index.element_count()
    }

    fn search(
        &self,
        tenant: &TenantScope,
        query: &str,
        query_embedding: Option<&[f32]>,
        limit: usize,
    ) -> GapResult<Vec<SearchHit>> {
        let augmented = normalize_multilingual_text(query);
        let all_visible = self.index.all_visible_bitset();
        self.index
            .search_with_visibility(tenant, &augmented, query_embedding, &all_visible, limit)
    }
}

/// Thin `Arc<C>` wrapper implementing `gap_ngc_sdk::Connector` so one connector instance backs
/// both `InProcess` (`BranchClient`) and `SdkMutationTarget` (`MutationTarget`).
#[derive(Debug)]
struct SharedConnector<C>(Arc<C>);

impl<C: Connector> Clone for SharedConnector<C> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

/// Derives a verified non-desktop [`OmniCallerCtx`] from GAP's propagated `CallContext.principal`
/// when a connector is invoked through `EmbeddedGateway` (`LocalIpc` / `OfflineLanPqc`) outside
/// `OmniGapEngine::execute`.
fn derive_caller_ctx_from_call_ctx(call_ctx: Option<&CallContext>) -> Option<OmniCallerCtx> {
    let principal = call_ctx?.principal.as_ref()?;
    let has_scope = |target: &str| principal.scopes.iter().any(|s| s == target);
    let permission = if has_scope("write") {
        "write".to_owned()
    } else if has_scope("playback") {
        "playback".to_owned()
    } else {
        "read".to_owned()
    };
    let is_guest = has_scope("guest:room");
    let paired_device_id = if permission == "write" || principal.id.trim().is_empty() {
        None
    } else {
        Some(principal.id.clone())
    };
    Some(OmniCallerCtx {
        permission,
        is_guest,
        paired_device_id,
        client_ip: std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        is_desktop_ipc: false,
        taint_risk_score: 0,
        room_member_token: None,
        action_target_device_id: None,
    })
}

impl<C: Connector> Connector for SharedConnector<C> {
    async fn describe(
        &self,
        request: gap_proto::ngc::v1::DescribeRequest,
        scope: CallScope,
    ) -> NgcResult<gap_proto::ngc::v1::DescribeResponse> {
        self.0.describe(request, scope).await
    }

    async fn query(
        &self,
        request: QueryRequest,
        scope: CallScope,
    ) -> NgcResult<BoxStream<gap_proto::ngc::v1::QueryResponse>> {
        if current_caller_ctx().is_none() {
            if let Some(derived) = derive_caller_ctx_from_call_ctx(request.ctx.as_ref()) {
                return scope_caller_ctx(derived, self.0.query(request, scope)).await;
            }
        }
        self.0.query(request, scope).await
    }

    async fn mutate(
        &self,
        request: gap_proto::ngc::v1::MutateRequest,
        scope: CallScope,
    ) -> NgcResult<gap_proto::ngc::v1::MutateResponse> {
        if current_caller_ctx().is_none() {
            if let Some(derived) = derive_caller_ctx_from_call_ctx(request.ctx.as_ref()) {
                return scope_caller_ctx(derived, self.0.mutate(request, scope)).await;
            }
        }
        self.0.mutate(request, scope).await
    }

    async fn subscribe(
        &self,
        request: gap_proto::ngc::v1::SubscribeRequest,
        scope: CallScope,
    ) -> NgcResult<BoxStream<gap_proto::ngc::v1::Event>> {
        self.0.subscribe(request, scope).await
    }

    async fn start_task(
        &self,
        request: gap_proto::ngc::v1::StartTaskRequest,
        scope: CallScope,
    ) -> NgcResult<gap_proto::ngc::v1::TaskStatus> {
        self.0.start_task(request, scope).await
    }

    async fn get_task(
        &self,
        request: gap_proto::ngc::v1::GetTaskRequest,
        scope: CallScope,
    ) -> NgcResult<gap_proto::ngc::v1::TaskStatus> {
        self.0.get_task(request, scope).await
    }

    async fn cancel_task(
        &self,
        request: gap_proto::ngc::v1::CancelTaskRequest,
        scope: CallScope,
    ) -> NgcResult<gap_proto::ngc::v1::TaskStatus> {
        self.0.cancel_task(request, scope).await
    }

    async fn watch_task(
        &self,
        request: gap_proto::ngc::v1::WatchTaskRequest,
        scope: CallScope,
    ) -> NgcResult<BoxStream<gap_proto::ngc::v1::TaskStatus>> {
        self.0.watch_task(request, scope).await
    }

    async fn sketch(
        &self,
        request: gap_proto::ngc::v1::SketchRequest,
        scope: CallScope,
    ) -> NgcResult<gap_proto::ngc::v1::SketchResponse> {
        self.0.sketch(request, scope).await
    }

    async fn explain(
        &self,
        request: QueryRequest,
        scope: CallScope,
    ) -> NgcResult<gap_proto::ngc::v1::ExplainResponse> {
        self.0.explain(request, scope).await
    }

    async fn health(
        &self,
        request: gap_proto::ngc::v1::HealthRequest,
        scope: CallScope,
    ) -> NgcResult<gap_proto::ngc::v1::HealthResponse> {
        self.0.health(request, scope).await
    }
}

/// Object-safe native NGC task delegation target for in-process connectors.
pub(crate) trait BranchTaskTarget: Send + Sync {
    fn start_task<'a>(
        &'a self,
        request: StartTaskRequest,
        scope: CallScope,
    ) -> TaskFuture<'a, ProtoTaskStatus>;

    fn get_task<'a>(
        &'a self,
        request: GetTaskRequest,
        scope: CallScope,
    ) -> TaskFuture<'a, ProtoTaskStatus>;

    fn cancel_task<'a>(
        &'a self,
        request: CancelTaskRequest,
        scope: CallScope,
    ) -> TaskFuture<'a, ProtoTaskStatus>;
}

impl<C: Connector + 'static> BranchTaskTarget for SharedConnector<C> {
    fn start_task<'a>(
        &'a self,
        request: StartTaskRequest,
        scope: CallScope,
    ) -> TaskFuture<'a, ProtoTaskStatus> {
        Box::pin(async move {
            self.0
                .start_task(request, scope)
                .await
                .map_err(|e| GapError::new(ErrorCode::BranchError, e.message()))
        })
    }

    fn get_task<'a>(
        &'a self,
        request: GetTaskRequest,
        scope: CallScope,
    ) -> TaskFuture<'a, ProtoTaskStatus> {
        Box::pin(async move {
            self.0
                .get_task(request, scope)
                .await
                .map_err(|e| GapError::new(ErrorCode::TaskNotFound, e.message()))
        })
    }

    fn cancel_task<'a>(
        &'a self,
        request: CancelTaskRequest,
        scope: CallScope,
    ) -> TaskFuture<'a, ProtoTaskStatus> {
        Box::pin(async move {
            self.0
                .cancel_task(request, scope)
                .await
                .map_err(|e| GapError::new(ErrorCode::TaskNotFound, e.message()))
        })
    }
}

type EmbedBranchRegistrar = Arc<
    dyn Fn(
            EmbeddedGatewayBuilder,
        ) -> Result<EmbeddedGatewayBuilder, gap_server::assemble::ServerConfigError>
        + Send
        + Sync,
>;

/// Registered branch specification + live in-process execution clients.
#[derive(Clone)]
pub struct BranchRegistration {
    pub input: BranchInput,
    pub client: Arc<dyn BranchClient>,
    pub mutator: Arc<dyn MutationTarget>,
    pub(crate) task_target: Arc<dyn BranchTaskTarget>,
    /// Optional `<mutation_name> -> <branch.compensate_op>` table for `REVERSIBLE` mutations & sagas.
    pub compensate_ops: BTreeMap<String, String>,
    pub(crate) embed_registrar: Option<EmbedBranchRegistrar>,
}

impl BranchRegistration {
    /// Builds a registration from an in-process `gap_ngc_sdk::Connector`.
    pub async fn from_in_process_connector<C: Connector + 'static>(
        branch_id: BranchId,
        trust: TrustTier,
        protocol: Protocol,
        connector: Arc<C>,
        compensate_ops: BTreeMap<String, String>,
    ) -> GapResult<Self> {
        let shared = SharedConnector(connector);
        let desc_resp = shared
            .describe(
                gap_proto::ngc::v1::DescribeRequest::default(),
                CallScope::for_test(TokioInstant::now() + Duration::from_secs(5)),
            )
            .await
            .map_err(|err| {
                GapError::new(
                    ErrorCode::BranchError,
                    format!(
                        "connector describe failed for `{branch_id}`: {}",
                        err.message()
                    ),
                )
            })?;

        let description = desc_resp
            .description
            .unwrap_or_else(ConnectorDescription::default);

        let uid = stable_branch_uid(&branch_id);
        let input = BranchInput {
            id: branch_id.clone(),
            uid,
            protocol,
            trust,
            endpoint: Endpoint {
                uri: format!("inproc://{branch_id}"),
                transport: "inproc".to_owned(),
            },
            description,
            status: gap_core::snapshot::BranchStatus::Active,
        };

        let srv_cfg = ServerConfig::default();
        let client: Arc<dyn BranchClient> =
            Arc::new(InProcess::from_connector(shared.clone(), srv_cfg));
        let task_target: Arc<dyn BranchTaskTarget> = Arc::new(shared.clone());
        let mutator: Arc<dyn MutationTarget> =
            Arc::new(SdkMutationTarget::new(Arc::new(shared.clone())));
        let embed_branch_id = branch_id;
        let embed_connector = shared;
        let embed_registrar: EmbedBranchRegistrar = Arc::new(move |builder| {
            builder.with_branch(embed_branch_id.as_str(), trust, embed_connector.clone())
        });

        Ok(Self {
            input,
            client,
            mutator,
            task_target,
            compensate_ops,
            embed_registrar: Some(embed_registrar),
        })
    }
}

fn stable_branch_uid(branch_id: &BranchId) -> BranchUid {
    let digest = blake3_hash(format!("omni-music-branch:{}", branch_id.as_str()).as_bytes());
    let mut rand_bytes = [0_u8; 10];
    rand_bytes.copy_from_slice(&digest[..10]);
    BranchUid::from_unix_ms(1_700_000_000_000, rand_bytes)
}

#[derive(Default)]
struct EngineCatalogState {
    branches: BTreeMap<BranchId, BranchRegistration>,
    joins: Vec<JoinEdge>,
}

struct EngineGapqlRunner {
    engine: Weak<OmniGapEngineInner>,
}

impl GapqlStepRunner for EngineGapqlRunner {
    fn run_gapql<'a>(
        &'a self,
        ctx: &'a RequestContext,
        document: &'a str,
        variables: &'a JsonValue,
        cancel: CancellationToken,
    ) -> TaskFuture<'a, JsonValue> {
        Box::pin(async move {
            let Some(inner) = self.engine.upgrade() else {
                return Err(GapError::new(
                    ErrorCode::Internal,
                    "OmniGapEngine dropped before TaskEngine step execution",
                ));
            };
            if cancel.is_cancelled() {
                return Err(GapError::new(ErrorCode::Cancelled, "task step canceled"));
            }
            let vars_map = variables.as_object().cloned().unwrap_or_default();
            let req = GraphqlRequest {
                query: Some(document.to_owned()),
                operation_name: None,
                variables: vars_map,
                extensions: JsonMap::new(),
            };
            let engine = OmniGapEngine { inner };
            let caller = caller_ctx_from_request(ctx);
            let resp = scope_caller_ctx(caller, engine.execute(ctx, req)).await;
            if let Some(first_err) = resp.errors.into_iter().next() {
                return Err(first_err);
            }
            Ok(resp.data.unwrap_or(JsonValue::Null))
        })
    }
}

/// Core GAP execution engine backing `/graphql`, `/mcp`, `/ag-ui`, `/a2a`, and Tauri IPC.
#[derive(Clone)]
pub struct OmniGapEngine {
    inner: Arc<OmniGapEngineInner>,
}

pub type MediaCancelHook = Arc<dyn Fn(&str) + Send + Sync>;

struct OmniSnapshotCacheMacHook {
    key: [u8; 32],
}

impl OmniSnapshotCacheMacHook {
    const ALGORITHM: &'static str = "blake3-keyed-256";
    const KEY_ID: &'static str = "omni-approval-key-v1";

    fn derive(secret_material: &[u8]) -> Self {
        Self {
            key: blake3::derive_key("omni.gap.snapshot_cache.sig.v1", secret_material),
        }
    }
}

impl std::fmt::Debug for OmniSnapshotCacheMacHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OmniSnapshotCacheMacHook")
            .field("algorithm", &Self::ALGORITHM)
            .field("key", &"[REDACTED]")
            .finish()
    }
}

impl SnapshotCacheSigner for OmniSnapshotCacheMacHook {
    fn sign(&self, payload: &[u8]) -> Result<SnapshotCacheSignature, SnapshotCacheError> {
        let tag = blake3::keyed_hash(&self.key, payload);
        Ok(SnapshotCacheSignature {
            algorithm: Self::ALGORITHM.to_owned(),
            key_id: Some(Self::KEY_ID.to_owned()),
            bytes: tag.as_bytes().to_vec(),
        })
    }
}

impl SnapshotCacheVerifier for OmniSnapshotCacheMacHook {
    fn verify(
        &self,
        payload: &[u8],
        signature: &SnapshotCacheSignature,
    ) -> Result<(), SnapshotCacheError> {
        if signature.algorithm != Self::ALGORITHM
            || signature.key_id.as_deref() != Some(Self::KEY_ID)
        {
            return Err(SnapshotCacheError::Miss(
                SnapshotCacheMiss::InvalidSignature {
                    reason: "unexpected omni snapshot cache signature algorithm or key_id"
                        .to_owned(),
                },
            ));
        }
        let expected = blake3::keyed_hash(&self.key, payload);
        if !ct_eq(expected.as_bytes(), &signature.bytes) {
            return Err(SnapshotCacheError::Miss(
                SnapshotCacheMiss::InvalidSignature {
                    reason: "omni snapshot cache keyed MAC mismatch".to_owned(),
                },
            ));
        }
        Ok(())
    }
}

fn omni_query_operation_hash(
    doc_hash: &[u8; 32],
    plan: &Plan,
    operation_name: Option<&str>,
) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"omni.response_cache.op.v1\0");
    hasher.update(doc_hash);
    let plan_digest = gap_plan::plan_hash(plan);
    hasher.update(plan_digest.as_bytes());
    if let Some(op_name) = operation_name {
        hasher.update(&[1]);
        hasher.update(&(op_name.len() as u64).to_le_bytes());
        hasher.update(op_name.as_bytes());
    } else {
        hasher.update(&[0]);
    }
    *hasher.finalize().as_bytes()
}

/// Precomputed snapshot-pinned Cedar equivalence-class index for batch operation visibility checks (`M21`).
pub struct SnapshotOpEquivalence {
    pub resources: Vec<ResourceAttributes>,
    pub op_index: std::collections::HashMap<String, usize>,
    pub index: ResourceEquivalenceIndex,
}

impl SnapshotOpEquivalence {
    fn from_snapshot(snapshot: &Snapshot) -> Self {
        let mut entries: Vec<(String, ResourceAttributes)> = Vec::new();
        for bd in snapshot.branches.values() {
            for op in &bd.operations {
                let op_id = op.id.as_str().to_owned();
                let mut res = ResourceAttributes::operation(
                    op_id.clone(),
                    omni_tenant_id(),
                    bd.id.as_str(),
                    bd.trust,
                    op.side_effect.level,
                );
                res.status = bd.status;
                res.classification = classification_for_operation(&op_id, op.id.name()).to_owned();
                res.group = op.group.as_str().to_owned();
                entries.push((op_id, res));
            }
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let mut resources = Vec::with_capacity(entries.len());
        let mut op_index = std::collections::HashMap::with_capacity(entries.len());
        for (idx, (op_id, res)) in entries.into_iter().enumerate() {
            op_index.insert(op_id, idx);
            resources.push(res);
        }
        let index = ResourceEquivalenceIndex::build(&resources);
        Self {
            resources,
            op_index,
            index,
        }
    }
}

struct NgcPeerUdsRuntime {
    shutdown: tokio_util::sync::CancellationToken,
    socket_path: std::path::PathBuf,
    task: tokio::task::JoinHandle<()>,
}

pub(crate) struct OmniGapEngineInner {
    pub stores: OmniGapStores,
    pub clock: Arc<dyn Clock>,
    pub snapshot: Arc<SnapshotHandle>,
    pub snapshot_cache: Arc<SnapshotCache>,
    pub snapshot_cache_from_cache: std::sync::atomic::AtomicBool,
    pub response_cache: Arc<ArcSwap<ResponseCache>>,
    pub registry_handle: Arc<ConnectorRegistryHandle>,
    pub plan_cache: Arc<PlanCache>,
    pub policy: Arc<CompiledPolicySet>,
    pub auto_approve_policy: Arc<CompiledPolicySet>,
    pub op_equivalence: Arc<ArcSwap<Option<Arc<SnapshotOpEquivalence>>>>,
    pub approval_gate: Arc<ApprovalGate>,
    pub mutation_pipeline: Arc<MutationPipeline>,
    pub saga_runner: Arc<SagaRunner>,
    pub discovery: Arc<ArcSwap<RouteDiscoveryService<Arc<dyn RoutingModel>>>>,
    pub redactor: Arc<Redactor>,
    pub registered_secrets: std::sync::Mutex<Vec<String>>,
    pub local_ipc_master_token_hash: RwLock<Option<String>>,
    pub s1_backend: Arc<RwLock<Option<Arc<dyn DecisionBackend>>>>,
    pub typed_s1_backend: Arc<RwLock<Option<Arc<OmniS1Backend>>>>,
    pub decision_service: Arc<OmniDecisionService>,
    pub embedder: RwLock<Option<Arc<dyn Embedder>>>,
    pub precomputed_embeddings: RwLock<Option<PrecomputedOmniEmbeddings>>,
    pub decision_log: Arc<InMemoryDecisionLog>,
    pub session_risk: Arc<SessionRiskTracker>,
    pub persisted_ops: Arc<OmniPersistedOpStore>,
    pub task_engine: RwLock<Option<Arc<TaskEngine>>>,
    pub media_cancel_hook: RwLock<Option<MediaCancelHook>>,
    pub handles: Arc<RwLock<Option<Weak<OmniRuntimeHandles>>>>,
    pub cursor_key: CursorKey,
    pub hardware_profile: Arc<gap_core::hw_profile::HardwareProfile>,
    pub engine_config: AdaptiveEngineConfig,
    pub limits_config: gap_core::config::LimitsConfig,
    catalog: RwLock<EngineCatalogState>,
    pub embedded: Arc<tokio::sync::OnceCell<Arc<EmbeddedGateway>>>,
    ngc_peer_uds_enabled: Arc<std::sync::atomic::AtomicBool>,
    ngc_peer_uds_endpoint: RwLock<Option<String>>,
    ngc_peer_uds_runtime: tokio::sync::Mutex<Option<NgcPeerUdsRuntime>>,
}

impl std::fmt::Debug for OmniGapEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OmniGapEngine")
            .field("snapshot_generation", &self.inner.snapshot.generation())
            .field("tenant", &omni_tenant_id())
            .finish()
    }
}

/// Resolves the `LocalIpc` Unix socket path while avoiding paths containing
/// whitespace (rejected by `EndpointUri::parse` / `OPS-052`, e.g. macOS
/// `Application Support`) or approaching the Unix `sun_path` limit (104 bytes on macOS).
pub(crate) fn resolve_local_ipc_socket_path(
    gap_dir: &std::path::Path,
    home_dir: Option<&std::path::Path>,
) -> std::path::PathBuf {
    let primary = gap_dir.join("omni.sock");
    let primary_str = primary.to_string_lossy();
    if !primary_str.chars().any(char::is_whitespace) && primary_str.len() < 100 {
        return primary;
    }
    if let Some(home) = home_dir {
        let home_str = home.to_string_lossy();
        if !home_str.chars().any(char::is_whitespace) {
            return home.join(".omni-music").join("omni.sock");
        }
    }
    primary
}

impl OmniGapEngine {
    /// Initializes a new [`OmniGapEngine`] backed by `stores` and `OMNI_CEDAR_POLICIES`.
    pub fn new(stores: OmniGapStores, clock: Arc<dyn Clock>) -> GapResult<Self> {
        let cedar_schema = omni_cedar_schema();
        let policy = Arc::new(CompiledPolicySet::compile(
            &cedar_schema,
            &[OMNI_CEDAR_POLICIES],
        )?);
        let auto_approve_policy = Arc::new(CompiledPolicySet::compile(
            &cedar_schema,
            &[OMNI_AUTO_APPROVE_POLICIES],
        )?);

        let mut initial_snapshot = Snapshot::empty_for_tenant(0, omni_tenant_id());
        initial_snapshot.policy_version = policy.policy_version_u64();
        let snapshot = Arc::new(SnapshotHandle::new(initial_snapshot));

        let registry_handle = Arc::new(ConnectorRegistryHandle::new(Arc::new(
            ConnectorRegistryBuilder::default().build(),
        )));
        let plan_cache = Arc::new(PlanCache::new(PlanCacheConfig::default()));

        let approval_gate = Arc::new(ApprovalGate::new(
            Arc::clone(&stores.tasks) as Arc<dyn gap_store::tasks::TaskStore>,
            Arc::clone(&clock),
            stores.approval_signing_key.clone(),
        ));
        let approval_replay_guard = Arc::new(ApprovalReplayGuard::new());

        let mutation_pipeline = Arc::new(MutationPipeline::new(MutationPipelineConfig {
            clock: Arc::clone(&clock),
            policy: Arc::clone(&policy),
            idempotency: Arc::clone(&stores.idempotency)
                as Arc<dyn gap_store::idempotency::IdempotencyStore>,
            audit: Arc::clone(&stores.audit) as Arc<dyn gap_store::audit::AuditLog>,
            approval_gate: Some(Arc::clone(&approval_gate)),
            approval_verifying_key: Some(stores.approval_verifying_key.clone()),
            approval_replay_guard: Arc::clone(&approval_replay_guard),
        }));

        let saga_runner = Arc::new(SagaRunner::new(
            Arc::clone(&mutation_pipeline),
            Arc::clone(&clock),
            Arc::clone(&stores.audit) as Arc<dyn gap_store::audit::AuditLog>,
            Arc::new(NoopSagaAlertSink) as Arc<dyn SagaAlertSink>,
        ));

        let redactor = Arc::new(Redactor::new());
        let discovery = Arc::new(ArcSwap::from_pointee(build_discovery_service(
            Arc::new(BaselineRouter::default()),
            None,
            Arc::clone(&policy),
            Arc::clone(&snapshot),
        )));

        let cursor_seed = blake3_hash(
            format!("omni-cursor-v1:{:?}", stores.gap_dir.to_string_lossy()).as_bytes(),
        );
        let cursor_key = CursorKey::from_array(cursor_seed);

        let session_risk = Arc::new(SessionRiskTracker::with_clock(
            SessionRiskConfig::default(),
            Arc::clone(&clock),
        ));
        let persisted_ops = Arc::new(OmniPersistedOpStore::new());
        let s1_backend = Arc::new(RwLock::new(None));
        let typed_s1_backend = Arc::new(RwLock::new(None));
        let handles_slot = Arc::new(RwLock::new(None));
        let decision_service = Arc::new(OmniDecisionService::new(
            Arc::clone(&typed_s1_backend),
            Arc::clone(&s1_backend),
            Arc::clone(&handles_slot),
            Arc::clone(&redactor),
            Duration::from_secs(10),
        ));

        let cache_root = stores.gap_dir.join("snapshot_cache");
        let cache_cfg = SnapshotCacheConfig::for_profile(&cache_root, Profile::Prod);
        let mac_secret = stores
            .approval_signing_key_hex()
            .unwrap_or_else(|_| stores.gap_dir.to_string_lossy().into_owned());
        let mac_hook = Arc::new(OmniSnapshotCacheMacHook::derive(mac_secret.as_bytes()));
        let snapshot_cache = Arc::new(
            SnapshotCache::with_config(cache_cfg)
                .with_signer(Arc::clone(&mac_hook) as Arc<dyn SnapshotCacheSigner>)
                .with_verifier(mac_hook as Arc<dyn SnapshotCacheVerifier>),
        );
        let snapshot_cache_from_cache = std::sync::atomic::AtomicBool::new(false);

        let resp_cache_enabled = std::env::var("OMNI_GAP_RESPONSE_CACHE")
            .ok()
            .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true"));
        let resp_cache_cfg = if resp_cache_enabled {
            ResponseCacheConfig::enabled_default()
        } else {
            ResponseCacheConfig::default()
        };
        let response_cache = Arc::new(ArcSwap::from_pointee(ResponseCache::new(resp_cache_cfg)));

        let hardware_profile = Arc::new(gap_core::hw_profile::HardwareProfile::detect());
        let engine_config = AdaptiveEngineConfig::default();
        let limits_config = gap_core::config::LimitsConfig {
            max_cost_units: 100_000,
            ..Default::default()
        };

        let inner = Arc::new(OmniGapEngineInner {
            stores,
            clock: Arc::clone(&clock),
            snapshot,
            snapshot_cache,
            snapshot_cache_from_cache,
            response_cache,
            registry_handle,
            plan_cache,
            policy,
            auto_approve_policy,
            op_equivalence: Arc::new(ArcSwap::from_pointee(None)),
            approval_gate,
            mutation_pipeline,
            saga_runner,
            discovery,
            redactor,
            registered_secrets: std::sync::Mutex::new(Vec::new()),
            local_ipc_master_token_hash: RwLock::new(None),
            s1_backend,
            typed_s1_backend,
            decision_service,
            embedder: RwLock::new(None),
            precomputed_embeddings: RwLock::new(None),
            decision_log: Arc::new(InMemoryDecisionLog::new()),
            session_risk,
            persisted_ops,
            task_engine: RwLock::new(None),
            media_cancel_hook: RwLock::new(None),
            handles: handles_slot,
            cursor_key,
            hardware_profile,
            engine_config,
            limits_config,
            catalog: RwLock::new(EngineCatalogState::default()),
            embedded: Arc::new(tokio::sync::OnceCell::new()),
            ngc_peer_uds_enabled: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            ngc_peer_uds_endpoint: RwLock::new(None),
            ngc_peer_uds_runtime: tokio::sync::Mutex::new(None),
        });

        let step_runner = Arc::new(EngineGapqlRunner {
            engine: Arc::downgrade(&inner),
        });
        let delegated_client = Arc::new(OmniDelegatedStepClient::new(Arc::downgrade(&inner)));
        let task_engine = Arc::new(
            TaskEngine::new(
                Arc::clone(&inner.stores.tasks) as Arc<dyn gap_store::tasks::TaskStore>,
                TaskEngineConfig::default(),
            )
            .with_clock(clock)
            .with_gapql_runner(step_runner)
            .with_delegated_client(delegated_client),
        );
        if let Ok(mut guard) = inner.task_engine.write() {
            *guard = Some(task_engine);
        }

        Ok(Self { inner })
    }

    /// Returns a cloned handle to the shared [`Redactor`] (`SEC-041`, `ADR-034`).
    #[must_use]
    pub fn redactor(&self) -> Arc<Redactor> {
        Arc::clone(&self.inner.redactor)
    }

    /// Returns the detected host [`gap_core::hw_profile::HardwareProfile`] (`GAP v2.2.0`, `M21`).
    #[must_use]
    pub fn hardware_profile(&self) -> Arc<gap_core::hw_profile::HardwareProfile> {
        Arc::clone(&self.inner.hardware_profile)
    }

    /// Returns the M21 [`AdaptiveEngineConfig`] propagated to `EmbeddedGateway`.
    #[must_use]
    pub fn adaptive_engine_config(&self) -> &AdaptiveEngineConfig {
        &self.inner.engine_config
    }

    /// Registers the master bearer token hash for authenticated `read`/`playback`/`write` calls
    /// over `LocalIpc` (`unix://` + `GAPB v1`). Never grants `host:desktop` or `is_desktop_ipc`.
    pub fn set_local_ipc_master_token(&self, token: &str) {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            return;
        }
        self.register_secret(trimmed);
        let digest = gap_sec::crypto::hex_encode(&blake3_hash(trimmed.as_bytes()));
        if let Ok(mut guard) = self.inner.local_ipc_master_token_hash.write() {
            *guard = Some(digest);
        }
    }

    /// Evaluates batch operation visibility using the snapshot-pinned Cedar
    /// [`ResourceEquivalenceIndex`] bitset (`GAP v2.2.0`, `M21`).
    #[must_use]
    pub fn visible_operation_bitset(
        &self,
        principal: &Principal,
        action: AuthzAction,
        authz_ctx: &AuthzContext,
    ) -> Option<(Arc<SnapshotOpEquivalence>, EquivalenceDecisionBitset)> {
        let eq = self.inner.op_equivalence.load_full().as_ref().clone()?;
        let bitset = self
            .inner
            .policy
            .evaluate_indexed_bitset(&eq.index, &eq.resources, principal, action, authz_ctx);
        Some((eq, bitset))
    }

    /// Returns the gateway [`gap_core::config::LimitsConfig`] propagated to MCP/AG-UI facades (`GAP v2.2.0`, `M20 r7-r12`).
    #[must_use]
    pub fn limits_config(&self) -> gap_core::config::LimitsConfig {
        self.inner.limits_config.clone()
    }

    /// Returns catalog [`gap_proto::ngc::v1::OperationDescriptor`] records keyed by `<branch>.<op_name>`.
    #[must_use]
    pub fn catalog_operation_descriptors(
        &self,
    ) -> std::collections::HashMap<String, gap_proto::ngc::v1::OperationDescriptor> {
        let mut map = std::collections::HashMap::new();
        if let Ok(catalog) = self.inner.catalog.read() {
            for (branch_id, reg) in &catalog.branches {
                for op in &reg.input.description.operations {
                    let key = format!("{}.{}", branch_id.as_str(), op.name);
                    map.insert(key, op.clone());
                }
            }
        }
        map
    }

    /// Returns deduplicated node categories across all registered catalog branches.
    #[must_use]
    pub fn catalog_node_categories(&self) -> Vec<String> {
        let mut seen = std::collections::BTreeSet::new();
        if let Ok(catalog) = self.inner.catalog.read() {
            for reg in catalog.branches.values() {
                if let Some(ref meta) = reg.input.description.meta {
                    for cat in &meta.node_categories {
                        let trimmed = cat.trim();
                        if !trimmed.is_empty() {
                            seen.insert(trimmed.to_owned());
                        }
                    }
                }
            }
        }
        seen.into_iter().collect()
    }

    #[cfg(test)]
    pub(crate) fn a2a_text_agent_for_test(&self) -> OmniA2aTextAgent {
        OmniA2aTextAgent::new(Arc::downgrade(&self.inner), Arc::clone(&self.inner.clock))
    }

    /// Registers a runtime secret (`server_token`, `guest_token`, API keys) with the shared
    /// [`Redactor`] and mirrors it into [`EmbeddedGateway`]'s transport `secret_redactor`.
    pub fn register_secret(&self, secret: &str) {
        let trimmed = secret.trim();
        if !trimmed.is_empty() {
            let sec = SecretString::from_slice(trimmed);
            self.inner.redactor.register_secret(&sec);
            if let Ok(mut list) = self.inner.registered_secrets.lock() {
                if !list.iter().any(|existing| existing == trimmed) {
                    list.push(trimmed.to_owned());
                }
            }
            if let Some(gw) = self.inner.embedded.get() {
                gw.assembled().app_state.secret_redactor.register_secret(&sec);
            }
        }
    }

    /// Lazily constructs and caches the zero-fork `GAP v2.2.0` (`Milestone M23 + M22 + v2.1.1`) [`EmbeddedGateway`]
    /// backed by `OMNI_CEDAR_POLICIES`, the registered in-process NGC connectors, [`OmniDecisionService`],
    /// and [`OmniA2aTextAgent`].
    pub async fn embedded_gateway(&self) -> GapResult<Arc<EmbeddedGateway>> {
        self.inner
            .embedded
            .get_or_try_init(|| {
                Box::pin(async {
                    let embedded_dir = self.inner.stores.gap_dir.join("embedded");
                    let policy_dir = embedded_dir.join("policies");
                    ensure_embedded_policy_files(&policy_dir)?;

                    let signing_key_hex = self.inner.stores.approval_signing_key_hex()?;
                    let mut cfg = gap_core::config::GapConfig {
                        profile: gap_core::config::Profile::Prod,
                        ..Default::default()
                    };
                    cfg.server.runtime = gap_core::config::RuntimeProfileConfig::default();
                    cfg.gateway.default_tenant = omni_tenant_id();
                    cfg.gateway.max_hops = OMNI_MAX_HOPS;
                    cfg.gateway.facade_spotlight = true;
                    cfg.gateway.operation_mode = Some(OperationMode::Open);
                    cfg.gateway.graphql_field_suggestions = Some(false);
                    cfg.gateway.response_cache.enabled =
                        self.inner.response_cache.load().is_enabled();
                    cfg.gateway.fast_path = gap_core::config::FastPathConfig::default();
                    cfg.engine = self.inner.engine_config.clone();
                    cfg.auth.allow_anonymous = false;
                    if let Ok(guard) = self.inner.local_ipc_master_token_hash.read() {
                        if let Some(ref key_hash) = *guard {
                            cfg.api_keys.push(gap_core::config::ApiKeySpec {
                                id: "agent-local-ipc".to_owned(),
                                key_hash: key_hash.clone(),
                                tenant: omni_tenant_id(),
                                scopes: vec![
                                    "read".to_owned(),
                                    "playback".to_owned(),
                                    "write".to_owned(),
                                ],
                            });
                        }
                    }
                    cfg.security.policy_dir = policy_dir.display().to_string();
                    cfg.security.four_eyes_approval = true;
                    cfg.audit.receipts_enabled = true;
                    cfg.audit.sync_read_receipts = true;
                    cfg.audit.signing_key_secret = Some(gap_core::config::SecretRef::Env {
                        var: "OMNI_GAP_SIGNING_KEY_HEX".to_owned(),
                    });
                    cfg.federation.inbound_enabled = false;
                    cfg.federation.node_id = OMNI_NODE_ID.to_owned();
                    cfg.federation.max_hops = OMNI_MAX_HOPS;

                    let registrars: Vec<EmbedBranchRegistrar> = self
                        .inner
                        .catalog
                        .read()
                        .map_err(|_| {
                            GapError::new(
                                ErrorCode::Internal,
                                "catalog lock poisoned during embedded gateway initialization",
                            )
                        })?
                        .branches
                        .values()
                        .filter_map(|b| b.embed_registrar.clone())
                        .collect();

                    let a2a_base_url = self
                        .runtime_handles()
                        .and_then(|h| {
                            h.headless_server_handle
                                .lock()
                                .ok()
                                .and_then(|g| g.as_ref().map(|s| format!("http://127.0.0.1:{}", s.port)))
                        })
                        .unwrap_or_else(|| "http://127.0.0.1:8080".to_owned());

                    let mut builder = EmbeddedGatewayBuilder::from_config(cfg)
                        .with_base_dir(&embedded_dir)
                        .with_sqlite_path(embedded_dir.join("gateway.db"))
                        .with_env("OMNI_GAP_SIGNING_KEY_HEX", signing_key_hex)
                        .with_peer_inbound(false)
                        .with_a2a_base_url(a2a_base_url)
                        .with_cedar_policy_with_schema(&omni_cedar_schema(), OMNI_CEDAR_POLICIES)
                        .map_err(|err| {
                            GapError::new(
                                ErrorCode::Internal,
                                format!("failed to compile Omni Cedar policies on EmbeddedGateway: {err}"),
                            )
                        })?
                        .with_decision_service(
                            Arc::clone(&self.inner.decision_service)
                                as Arc<dyn gap_core::decision::DecisionEvaluationService>,
                        )
                        .with_a2a_text_agent(Arc::new(OmniA2aTextAgent::new(
                            Arc::downgrade(&self.inner),
                            Arc::clone(&self.inner.clock),
                        )));

                    for registrar in registrars {
                        builder = registrar(builder).map_err(|err| {
                            GapError::new(
                                ErrorCode::Internal,
                                format!("failed to register branch on EmbeddedGateway: {err}"),
                            )
                        })?;
                    }

                    let gw = Box::pin(builder.build()).await.map_err(|err| {
                        GapError::new(
                            ErrorCode::Internal,
                            format!("EmbeddedGateway initialization failed: {err}"),
                        )
                    })?;

                    if !gw.warnings().is_empty() {
                        let branch_count = gw.assembled().snapshot_handle.pin().branches.len();
                        let summary: Vec<String> = gw
                            .warnings()
                            .iter()
                            .map(|w| format!("{}: {}", w.branch_id, w.message))
                            .collect();
                        if branch_count >= 7 {
                            return Err(GapError::new(
                                ErrorCode::Internal,
                                format!(
                                    "EmbeddedGateway reported composition warnings: {}",
                                    summary.join("; ")
                                ),
                            ));
                        }
                        tracing::warn!(
                            "EmbeddedGateway partial-branch composition warnings: {}",
                            summary.join("; ")
                        );
                    }

                    if let Ok(secrets) = self.inner.registered_secrets.lock() {
                        let target_redactor = &gw.assembled().app_state.secret_redactor;
                        for sec in secrets.iter() {
                            target_redactor.register_secret(&SecretString::from_slice(sec));
                        }
                    }

                    match crate::gap_gateway::lan_cert::load_or_create_lan_pqc_material(
                        &embedded_dir,
                        gw.transport_controller().lan_node_id(),
                        None,
                    ) {
                        Ok(mat) => gw.transport_controller().set_lan_tls_material(mat),
                        Err(err) => {
                            tracing::warn!(
                                "failed to initialize offline LAN PQC TLS certificate (non-fatal): {err}"
                            );
                        }
                    }

                    Ok(Arc::new(gw))
                })
            })
            .await
            .map(Arc::clone)
    }

    /// Exposes the zero-fork `gap-transport` explicit router (`router_without_fallback`) from
    /// [`Self::embedded_gateway`].
    pub async fn embedded_routes_explicit(&self) -> GapResult<axum::Router> {
        Ok(Box::pin(self.embedded_gateway()).await?.routes_explicit())
    }

    /// Hot-toggles local UDS/named-pipe/stdio IPC on the embedded GAP v1.3.0 [`TransportModeController`]
    /// (`OPS-050`, `OPS-055`, `FED-020`).
    pub async fn enable_local_ipc(
        &self,
        cfg: LocalIpcModeConfig,
    ) -> GapResult<TransportModesStatusSnapshot> {
        let gw = Box::pin(self.embedded_gateway()).await?;
        gw.enable_local_ipc(cfg)
            .await
            .map_err(|err| GapError::new(ErrorCode::Internal, format!("enable_local_ipc failed: {err}")))
    }

    /// Hot-toggles all 0..3 GAP v1.3.0 transport modes atomically (`OPS-050`).
    pub async fn set_transport_modes(
        &self,
        modes: TransportModesConfig,
    ) -> GapResult<TransportModesStatusSnapshot> {
        let gw = Box::pin(self.embedded_gateway()).await?;
        gw.set_transport_modes(modes)
            .await
            .map_err(|err| GapError::new(ErrorCode::Internal, format!("set_transport_modes failed: {err}")))
    }

    /// Returns the default Unix socket path used for `LocalIpc` (`{gap_dir}/omni.sock`,
    /// falling back to `$HOME/.omni-music/omni.sock` when the primary path contains
    /// whitespace or approaches the Unix `sun_path` length limit).
    #[must_use]
    pub fn default_local_ipc_socket_path(&self) -> std::path::PathBuf {
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        resolve_local_ipc_socket_path(&self.inner.stores.gap_dir, home.as_deref())
    }

    /// Enables the default `{gap_dir}/omni.sock` `LocalIpc` (`unix://` + `GAPB v1`) listener,
    /// safely removing any stale inactive socket file prior to bind.
    pub async fn enable_default_local_ipc(&self) -> GapResult<TransportModesStatusSnapshot> {
        let sock_path = self.default_local_ipc_socket_path();
        #[cfg(unix)]
        {
            use std::os::unix::fs::FileTypeExt;
            let already_enabled = self
                .transport_modes_status()
                .is_some_and(|s| s.local_ipc.enabled);
            if !already_enabled {
                if let Ok(meta) = std::fs::symlink_metadata(&sock_path) {
                    if meta.file_type().is_socket() {
                        let _ = std::fs::remove_file(&sock_path);
                    }
                }
            }
        }
        self.enable_local_ipc(LocalIpcModeConfig {
            enabled: true,
            unix_socket: Some(sock_path.display().to_string()),
            ..Default::default()
        })
        .await
    }

    /// Disables `LocalIpc` while preserving other active transport modes.
    pub async fn disable_local_ipc(&self) -> GapResult<TransportModesStatusSnapshot> {
        let gw = Box::pin(self.embedded_gateway()).await?;
        let mut modes = gw.transport_controller().active_modes();
        modes.local_ipc.enabled = false;
        gw.set_transport_modes(modes).await.map_err(|err| {
            GapError::new(
                ErrorCode::Internal,
                format!("disable_local_ipc failed: {err}"),
            )
        })
    }

    /// Enables `OfflineLanPqc` (`lan+pqc://` hybrid PQC TLS 1.3 `X25519MLKEM768` + `ML-DSA-65 + Ed25519`)
    /// with a persistent RFC 8410 Ed25519 leaf certificate refreshed for `lan_ip_san`.
    pub async fn enable_offline_lan_pqc(
        &self,
        listen_addr: String,
        lan_ip_san: Option<&str>,
    ) -> GapResult<TransportModesStatusSnapshot> {
        let gw = Box::pin(self.embedded_gateway()).await?;
        let embedded_dir = self.inner.stores.gap_dir.join("embedded");
        let mat = crate::gap_gateway::lan_cert::load_or_create_lan_pqc_material(
            &embedded_dir,
            gw.transport_controller().lan_node_id(),
            lan_ip_san,
        )?;
        gw.transport_controller().set_lan_tls_material(mat);
        gw.enable_offline_lan(OfflineLanModeConfig {
            enabled: true,
            listen: listen_addr,
            ..Default::default()
        })
        .await
        .map_err(|err| {
            GapError::new(
                ErrorCode::Internal,
                format!("enable_offline_lan_pqc failed: {err}"),
            )
        })
    }

    /// Disables `OfflineLanPqc` while preserving other active transport modes.
    pub async fn disable_offline_lan_pqc(&self) -> GapResult<TransportModesStatusSnapshot> {
        let gw = Box::pin(self.embedded_gateway()).await?;
        let mut modes = gw.transport_controller().active_modes();
        modes.offline_lan.enabled = false;
        gw.set_transport_modes(modes).await.map_err(|err| {
            GapError::new(
                ErrorCode::Internal,
                format!("disable_offline_lan_pqc failed: {err}"),
            )
        })
    }

    /// Returns `(node_id, fingerprint_hex, paired_peers)` for `OfflineLanPqc` once initialized.
    #[must_use]
    pub fn offline_lan_identity_summary(&self) -> Option<(String, String, usize)> {
        let gw = self.inner.embedded.get()?;
        let ctrl = gw.transport_controller();
        let node_id = ctrl.lan_node_id().to_owned();
        let fp_hex = ctrl
            .lan_identity()
            .public_key()
            .ok()
            .map(|pk| pk.fingerprint().to_hex())
            .unwrap_or_default();
        let paired_peers = ctrl.trust_store().len();
        Some((node_id, fp_hex, paired_peers))
    }

    /// Resolves the canonical NGC-over-UDS peer socket path (`~/.gap/run/omni-music.sock`).
    #[must_use]
    pub fn default_ngc_peer_uds_socket_path(&self) -> std::path::PathBuf {
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        crate::gap_gateway::peer_inbound::resolve_ngc_peer_uds_socket_path(home.as_deref())
    }

    /// Returns `(enabled, bound_endpoint_uri)` for the NGC-over-UDS peer listener (`FED-020`).
    #[must_use]
    pub fn ngc_peer_uds_status(&self) -> (bool, Option<String>) {
        let enabled = self
            .inner
            .ngc_peer_uds_enabled
            .load(std::sync::atomic::Ordering::Acquire);
        let endpoint = self
            .inner
            .ngc_peer_uds_endpoint
            .read()
            .ok()
            .and_then(|g| g.clone());
        (enabled, endpoint)
    }

    /// Starts the NGC-over-UDS NDJSON-RPC 2.0 peer listener at `socket_path` wrapping
    /// [`crate::gap_gateway::peer_inbound::OmniPeerBackend`] so external GAP Supergraphs can
    /// mount Omni Music purely over `[branches.peer] transport = "unix"` (`FED-020`, `FED-027`).
    #[cfg(unix)]
    pub async fn enable_ngc_peer_uds(
        self: &Arc<Self>,
        socket_path: std::path::PathBuf,
    ) -> GapResult<String> {
        let mut guard = self.inner.ngc_peer_uds_runtime.lock().await;
        if let Some(ref existing) = *guard {
            if existing.socket_path == socket_path
                && self
                    .inner
                    .ngc_peer_uds_enabled
                    .load(std::sync::atomic::Ordering::Acquire)
            {
                return Ok(format!("unix://{}", socket_path.display()));
            }
        }
        if let Some(old) = guard.take() {
            self.inner
                .ngc_peer_uds_enabled
                .store(false, std::sync::atomic::Ordering::Release);
            old.shutdown.cancel();
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), old.task).await;
            let _ = std::fs::remove_file(&old.socket_path);
        }

        let Some(handles) = self.runtime_handles() else {
            return Err(GapError::new(
                ErrorCode::Internal,
                "runtime handles unavailable for NGC-over-UDS peer listener",
            ));
        };

        let listener = gap_ngc_sdk::uds::bind_secure_uds(&socket_path).map_err(|err| {
            GapError::new(
                ErrorCode::Internal,
                format!("failed to bind NGC-over-UDS socket {}: {err}", socket_path.display()),
            )
        })?;
        let owner_uid = gap_ngc_sdk::uds::socket_owner_uid(&socket_path).map_err(|err| {
            let _ = std::fs::remove_file(&socket_path);
            GapError::new(
                ErrorCode::Internal,
                format!("failed to inspect NGC-over-UDS socket owner: {err}"),
            )
        })?;

        let peer_token_hash = Arc::new(RwLock::new(
            handles
                .federation_peer_token()
                .map(|raw| raw.trim().to_owned())
                .filter(|s| !s.is_empty())
                .map(|raw| {
                    self.register_secret(&raw);
                    gap_sec::crypto::hex_encode(&gap_sec::crypto::blake3_hash(raw.as_bytes()))
                }),
        ));

        self.inner
            .ngc_peer_uds_enabled
            .store(true, std::sync::atomic::Ordering::Release);
        let core = crate::gap_gateway::peer_inbound::build_uds_peer_server_core(
            Arc::clone(self),
            handles,
            Arc::clone(&self.inner.clock),
            Arc::clone(&self.inner.ngc_peer_uds_enabled),
            peer_token_hash,
            owner_uid,
        );
        let shutdown = tokio_util::sync::CancellationToken::new();
        let task_shutdown = shutdown.clone();
        let task_sock = socket_path.clone();
        let enabled_flag = Arc::clone(&self.inner.ngc_peer_uds_enabled);
        let task = tokio::spawn(async move {
            let _ = gap_ngc_sdk::uds::serve_uds_with_listener(
                listener,
                owner_uid,
                core,
                gap_ngc_sdk::uds::UdsServeOptions::default(),
                task_shutdown,
            )
            .await;
            enabled_flag.store(false, std::sync::atomic::Ordering::Release);
            let _ = std::fs::remove_file(&task_sock);
        });

        let endpoint = format!("unix://{}", socket_path.display());
        if let Ok(mut ep_guard) = self.inner.ngc_peer_uds_endpoint.write() {
            *ep_guard = Some(endpoint.clone());
        }
        *guard = Some(NgcPeerUdsRuntime {
            shutdown,
            socket_path,
            task,
        });
        Ok(endpoint)
    }

    #[cfg(not(unix))]
    pub async fn enable_ngc_peer_uds(
        self: &Arc<Self>,
        _socket_path: std::path::PathBuf,
    ) -> GapResult<String> {
        Err(GapError::new(
            ErrorCode::UnsupportedFeature,
            "NGC-over-UDS peer listener requires Unix domain sockets",
        ))
    }

    /// Starts the NGC-over-UDS listener at [`Self::default_ngc_peer_uds_socket_path`].
    pub async fn enable_default_ngc_peer_uds(self: &Arc<Self>) -> GapResult<String> {
        let sock_path = self.default_ngc_peer_uds_socket_path();
        self.enable_ngc_peer_uds(sock_path).await
    }

    /// Stops the NGC-over-UDS peer listener cleanly and removes its socket file.
    pub async fn disable_ngc_peer_uds(&self) {
        self.inner
            .ngc_peer_uds_enabled
            .store(false, std::sync::atomic::Ordering::Release);
        if let Ok(mut ep_guard) = self.inner.ngc_peer_uds_endpoint.write() {
            *ep_guard = None;
        }
        let runtime = {
            let mut guard = self.inner.ngc_peer_uds_runtime.lock().await;
            guard.take()
        };
        if let Some(rt) = runtime {
            rt.shutdown.cancel();
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), rt.task).await;
            let _ = std::fs::remove_file(&rt.socket_path);
        }
    }

    /// Gracefully stops all embedded transport listeners (`local_ipc`, `ngc_peer_uds`, `offline_lan`, `http_server`)
    /// and removes the Unix socket files.
    pub async fn shutdown_transports(&self) {
        self.disable_ngc_peer_uds().await;
        if let Some(gw) = self.inner.embedded.get() {
            let _ = gw.set_transport_modes(TransportModesConfig::default()).await;
        }
    }

    /// Returns the live [`TransportModesStatusSnapshot`] if [`Self::embedded_gateway`] has been initialized.
    #[must_use]
    pub fn transport_modes_status(&self) -> Option<TransportModesStatusSnapshot> {
        self.inner
            .embedded
            .get()
            .map(|gw| gw.transport_controller().status())
    }

    /// Evaluates a bounded non-generative `GQL-025` decision batch via [`OmniDecisionService`],
    /// enforcing Cedar `Action::"Discover"` authorization on `gap.decide` without instantiating
    /// a duplicate [`EmbeddedGateway`].
    pub async fn decide(
        &self,
        ctx: &RequestContext,
        req: gap_core::decision::DecideBatchRequest,
    ) -> GapResult<gap_core::decision::DecisionBatchView> {
        use gap_core::decision::DecisionEvaluationService as _;

        let res = ResourceAttributes::operation(
            "gap.decide",
            omni_tenant_id(),
            "gap",
            gap_core::snapshot::TrustTier::T0,
            gap_core::snapshot::SideEffectLevel::None,
        );
        let caller = caller_ctx_from_request(ctx);
        let authz_ctx =
            AuthzContext::from_request(ctx, self.inner.clock.unix_millis(), caller.taint_risk_score);
        if self
            .inner
            .policy
            .evaluate_single(&ctx.principal, AuthzAction::Discover, &res, &authz_ctx)
            .decision
            != DecisionKind::Allow
        {
            return Err(GapError::new(ErrorCode::Forbidden, "access denied"));
        }
        Box::pin(self.inner.decision_service.evaluate_decisions(ctx, req)).await
    }

    fn rebuild_discovery_service(&self) {
        let backend_opt = self
            .inner
            .s1_backend
            .read()
            .ok()
            .and_then(|g| g.clone());
        let embedder_opt = self.inner.embedder.read().ok().and_then(|g| g.clone());
        let router: Arc<dyn RoutingModel> = match backend_opt {
            Some(be) => Arc::new(S1RouterAdapter::new(be, S1AdapterConfig::default())),
            None => Arc::new(BaselineRouter::default()),
        };
        let service = build_discovery_service(
            router,
            embedder_opt,
            Arc::clone(&self.inner.policy),
            Arc::clone(&self.inner.snapshot),
        );
        self.inner.discovery.store(Arc::new(service));
    }

    /// Configures a System-1 [`DecisionBackend`] (e.g. `ReceptronLayaBackend` over
    /// `ReqwestDecisionTransport`) on `RouteDiscoveryService` (with automatic baseline fallback).
    pub fn set_s1_backend(&self, backend: Option<Arc<dyn DecisionBackend>>) {
        if backend.is_none() {
            if let Ok(mut tg) = self.inner.typed_s1_backend.write() {
                *tg = None;
            }
        }
        if let Ok(mut guard) = self.inner.s1_backend.write() {
            *guard = backend;
        }
        self.rebuild_discovery_service();
    }

    /// Configures a concrete [`OmniS1Backend`] for both `RouteDiscoveryService` and `Query.gap.decide`.
    pub fn set_typed_s1_backend(&self, backend: Option<Arc<OmniS1Backend>>) {
        if let Ok(mut guard) = self.inner.typed_s1_backend.write() {
            *guard = backend.clone();
        }
        let trait_obj = backend.map(|b| b as Arc<dyn DecisionBackend>);
        if let Ok(mut guard) = self.inner.s1_backend.write() {
            *guard = trait_obj;
        }
        self.rebuild_discovery_service();
    }

    /// Returns the active concrete [`OmniS1Backend`] if configured or initialized in runtime settings.
    #[must_use]
    pub fn typed_s1_backend(&self) -> Option<Arc<OmniS1Backend>> {
        if let Ok(guard) = self.inner.typed_s1_backend.read() {
            if let Some(ref be) = *guard {
                return Some(Arc::clone(be));
            }
        }
        if let Some(handles) = self.runtime_handles() {
            return crate::app_settings::get_or_init_active_s1_backend(&handles.app_data_dir());
        }
        None
    }

    /// Returns the raw [`DecisionBackend`] configured on this engine, if any.
    #[must_use]
    pub fn raw_s1_backend(&self) -> Option<Arc<dyn DecisionBackend>> {
        self.inner.s1_backend.read().ok().and_then(|g| g.clone())
    }

    pub(crate) fn from_inner(inner: Arc<OmniGapEngineInner>) -> Self {
        Self { inner }
    }

    /// Attaches weak [`OmniRuntimeHandles`] so delegated `librarian` tasks can invoke `agent_chat_with_gap`.
    pub fn set_runtime_handles(&self, handles: Weak<OmniRuntimeHandles>) {
        if let Ok(mut guard) = self.inner.handles.write() {
            *guard = Some(handles);
        }
    }

    #[must_use]
    pub fn runtime_handles(&self) -> Option<Arc<OmniRuntimeHandles>> {
        self.inner
            .handles
            .read()
            .ok()
            .and_then(|g| g.as_ref().and_then(Weak::upgrade))
    }

    /// Configures an M13 [`Embedder`] and optional precomputed dense vectors for [`BoundedElementIndex`],
    /// rebuilding `RouteDiscoveryService` and republishing the active snapshot index when needed.
    pub fn set_embedder_with_vectors(
        &self,
        embedder: Option<Arc<dyn Embedder>>,
        precomputed: Option<PrecomputedOmniEmbeddings>,
    ) -> GapResult<u64> {
        if let Ok(mut guard) = self.inner.embedder.write() {
            *guard = embedder;
        }
        if let Ok(mut guard) = self.inner.precomputed_embeddings.write() {
            *guard = precomputed;
        }
        self.rebuild_discovery_service();
        let catalog = self.inner.catalog.read().map_err(|_| {
            GapError::new(
                ErrorCode::Internal,
                "catalog lock poisoned during embedder refresh",
            )
        })?;
        if catalog.branches.is_empty() {
            return Ok(self.inner.snapshot.generation());
        }
        self.publish_catalog_locked(&catalog)
    }

    /// Initializes optional M13 embeddings from `OMNI_GAP_EMBEDDING_*` env vars.
    ///
    /// When unset (default), performs zero network calls and preserves deterministic
    /// `MultilingualElementSearch` BM25 discovery. When configured, precomputes vectors and
    /// switches the index to [`gap_snapshot::BoundedElementIndex`] with automatic
    /// `GAP_DISCOVERY_DEGRADED` BM25 fallback on error/timeout/dimension mismatch.
    pub async fn attach_configured_embeddings(&self) {
        let embedder = match build_env_embedder(Arc::clone(&self.inner.redactor)) {
            Ok(Some(emb)) => emb,
            Ok(None) => return,
            Err(err) => {
                tracing::warn!(
                    "{}",
                    self.inner
                        .redactor
                        .redact_error_message(&format!("GAP_DISCOVERY_DEGRADED: {err}"))
                );
                return;
            }
        };

        let snap = self.pin_snapshot();
        let branches: Vec<Arc<gap_core::snapshot::BranchDescriptor>> =
            snap.branches.values().cloned().collect();
        let precomputed =
            precompute_snapshot_embeddings(&branches, &*embedder, 64, &self.inner.redactor).await;
        if let Some(ref warn) = precomputed.degraded_warning {
            tracing::warn!("{warn}");
        }
        if let Err(err) = self.set_embedder_with_vectors(Some(embedder), Some(precomputed)) {
            tracing::warn!("failed to attach configured GAP embeddings: {err}");
        }
    }

    /// Registers/replaces branches and cross-branch joins, recomposes the supergraph schema &
    /// multilingual element index, and atomically publishes generation `g + 1` via `SnapshotHandle`.
    pub fn register_and_publish(
        &self,
        branches: Vec<BranchRegistration>,
        joins: Vec<JoinEdge>,
    ) -> GapResult<u64> {
        let mut catalog = self.inner.catalog.write().map_err(|_| {
            GapError::new(
                ErrorCode::Internal,
                "catalog lock poisoned during snapshot publish",
            )
        })?;

        for branch in branches {
            catalog.branches.insert(branch.input.id.clone(), branch);
        }
        for edge in joins {
            if let Some(existing) = catalog.joins.iter_mut().find(|e| e.id == edge.id) {
                *existing = edge;
            } else {
                catalog.joins.push(edge);
            }
        }

        self.publish_catalog_locked(&catalog)
    }

    /// Convenience helper registering a single branch connector + optional joins.
    pub async fn register_connector<C: Connector + 'static>(
        &self,
        branch_id: &str,
        trust: TrustTier,
        protocol: Protocol,
        connector: Arc<C>,
        compensate_ops: BTreeMap<String, String>,
        joins: Vec<JoinEdge>,
    ) -> GapResult<u64> {
        let id = BranchId::new(branch_id)?;
        let reg = BranchRegistration::from_in_process_connector(
            id,
            trust,
            protocol,
            connector,
            compensate_ops,
        )
        .await?;
        self.register_and_publish(vec![reg], joins)
    }

    fn publish_catalog_locked(&self, catalog: &EngineCatalogState) -> GapResult<u64> {
        let inputs: Vec<BranchInput> = catalog.branches.values().map(|b| b.input.clone()).collect();
        let composition = compose(&inputs).map_err(|e| e.error)?;

        let current = self.inner.snapshot.pin();
        let mut next = SnapshotBuilder::new(&current, composition)
            .built_at(self.inner.clock.now_timestamp())
            .builder("omni-gap-engine")
            .build();
        next.tenant_id = omni_tenant_id();
        next.policy_version = self.inner.policy.policy_version_u64();

        let join_graph = JoinGraph::from_active_only(catalog.joins.iter().cloned());
        if join_graph.active_edge_count() > 0 {
            let mut schema_owned = next.schema.as_ref().clone();
            inject_join_fields_into_schema(&mut schema_owned, &next, &join_graph)?;
            next.schema = Arc::new(schema_owned);
        }
        next.joins = Arc::new(join_graph);

        let precomputed_opt = self
            .inner
            .precomputed_embeddings
            .read()
            .ok()
            .and_then(|g| g.clone());
        let has_embedder = self
            .inner
            .embedder
            .read()
            .ok()
            .is_some_and(|g| g.is_some());
        if has_embedder {
            let bounded = build_bounded_index_from_snapshot(
                &next,
                &next.tenant_id,
                precomputed_opt.as_ref(),
            )?;
            next.index = Arc::new(bounded);
        } else {
            let search_index = MultilingualElementSearch::build_from_snapshot(&next)?;
            next.index = Arc::new(search_index);
        }
        if next.calibration.is_none() {
            let key = gap_route::CalibrationVersionKey {
                router_model_id: "baseline".to_owned(),
                embedding_model_id: next.index.embedding_model_id().map(str::to_owned),
                option_format_version: gap_route::s1_adapter::OPTION_FORMAT_VERSION,
            };
            next.calibration = Some(Arc::new(gap_core::snapshot::CalibrationTable {
                model_id: key.encode_binding(),
                temperature: gap_route::TEMP_MIN,
                abstention_threshold: 0.15,
                quantile_scores: vec![
                    gap_route::TEMP_MIN,
                    0.48,
                    0.48,
                    gap_route::TEMP_MIN,
                    0.84,
                    0.84,
                    gap_route::TEMP_MIN,
                    0.91,
                    0.91,
                    gap_route::TEMP_MIN,
                    0.93,
                    0.93,
                ],
                sample_count: 500,
            }));
        }

        let mut reg_builder =
            ConnectorRegistryBuilder::default().with_clock(Arc::clone(&self.inner.clock));
        for reg in catalog.branches.values() {
            reg_builder = reg_builder.register(
                reg.input.uid,
                Arc::clone(&reg.client),
                reg.input
                    .description
                    .limits
                    .as_ref()
                    .map_or(64, |l| l.max_in_flight.max(1)),
            );
        }
        let _ = self
            .inner
            .registry_handle
            .swap(Arc::new(reg_builder.build()));

        if !catalog.branches.is_empty() {
            let live_meta = CachedSnapshotMetadata::from_snapshot(&next);
            let cache_key = live_meta.cache_key();
            let Ok(res) = self.inner.snapshot_cache.load_or_populate(&cache_key, |miss| {
                tracing::debug!(
                    reason = %miss,
                    "omni snapshot cache miss; persisting compiled snapshot metadata"
                );
                Ok::<_, std::convert::Infallible>(live_meta.clone())
            });
            self.inner
                .snapshot_cache_from_cache
                .store(res.from_cache, std::sync::atomic::Ordering::Release);
        }

        self.inner
            .op_equivalence
            .store(Arc::new(Some(Arc::new(SnapshotOpEquivalence::from_snapshot(&next)))));

        self.inner.snapshot.publish(next).map_err(|err| {
            GapError::new(
                ErrorCode::Internal,
                format!("failed to publish GAP snapshot generation: {err}"),
            )
        })
    }

    /// Pins the active [`Snapshot`] wait-freely and returns a handle to it.
    #[must_use]
    pub fn pin_snapshot(&self) -> Arc<Snapshot> {
        self.inner.snapshot.pin()
    }

    /// Borrows the atomic BLAKE3-verified [`SnapshotCache`] (`OPS-054`).
    #[must_use]
    pub fn snapshot_cache(&self) -> &Arc<SnapshotCache> {
        &self.inner.snapshot_cache
    }

    /// Returns `true` when the most recent non-empty snapshot catalog publication loaded from warm
    /// [`SnapshotCache`] disk storage (`OPS-054`).
    #[must_use]
    pub fn snapshot_cache_from_cache(&self) -> bool {
        self.inner
            .snapshot_cache_from_cache
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// Returns the active opt-in Cedar-scoped [`ResponseCache`] (`RUN-097`).
    #[must_use]
    pub fn response_cache(&self) -> Arc<ResponseCache> {
        self.inner.response_cache.load_full()
    }

    /// Atomically reconfigures the opt-in [`ResponseCache`] (`RUN-097`).
    pub fn set_response_cache_config(&self, cfg: ResponseCacheConfig) -> GapResult<()> {
        let next = ResponseCache::try_new(cfg).map_err(|err| {
            GapError::new(
                ErrorCode::ValidationError,
                format!("invalid response cache configuration: {err}"),
            )
        })?;
        self.inner.response_cache.store(Arc::new(next));
        Ok(())
    }

    /// Invalidates all cached GraphQL query responses referencing `branch_id` under `omni-music` (`RUN-099`).
    pub fn invalidate_response_cache_branch(&self, branch_id: &BranchId) {
        let cache = self.inner.response_cache.load();
        if cache.is_enabled() {
            let _ = cache.invalidate_branch(&omni_tenant_id(), branch_id);
        }
    }

    /// Borrows the underlying [`OmniGapStores`].
    #[must_use]
    pub fn stores(&self) -> &OmniGapStores {
        &self.inner.stores
    }

    /// Returns a cloned handle to [`TaskEngine`].
    pub fn task_engine(&self) -> GapResult<Arc<TaskEngine>> {
        self.inner
            .task_engine
            .read()
            .map_err(|_| GapError::new(ErrorCode::Internal, "task engine lock poisoned"))?
            .clone()
            .ok_or_else(|| GapError::new(ErrorCode::Internal, "TaskEngine not initialized"))
    }

    /// Borrows the gateway [`ApprovalGate`].
    #[must_use]
    pub fn approval_gate(&self) -> &Arc<ApprovalGate> {
        &self.inner.approval_gate
    }

    /// Returns a cloned handle to the compiled Cedar [`CompiledPolicySet`].
    #[must_use]
    pub fn policy(&self) -> Arc<CompiledPolicySet> {
        Arc::clone(&self.inner.policy)
    }

    /// Returns a cloned handle to the compiled auto-approve Cedar policy set.
    #[must_use]
    pub fn auto_approve_policy(&self) -> Arc<CompiledPolicySet> {
        Arc::clone(&self.inner.auto_approve_policy)
    }

    /// Returns the gateway [`Clock`].
    #[must_use]
    pub fn clock(&self) -> Arc<dyn Clock> {
        Arc::clone(&self.inner.clock)
    }

    /// Returns the active lock-free [`ConnectorRegistry`] snapshot.
    #[must_use]
    pub fn registry(&self) -> Arc<ConnectorRegistry> {
        self.inner.registry_handle.current()
    }

    /// Returns a cloned handle to the gateway [`InMemoryDecisionLog`].
    #[must_use]
    pub fn decision_log(&self) -> Arc<InMemoryDecisionLog> {
        Arc::clone(&self.inner.decision_log)
    }

    /// Returns a cloned handle to the [`MutationPipeline`].
    #[must_use]
    pub fn mutation_pipeline(&self) -> Arc<MutationPipeline> {
        Arc::clone(&self.inner.mutation_pipeline)
    }

    /// Returns the Rule-of-Two [`SessionRiskTracker`].
    #[must_use]
    pub fn session_risk(&self) -> Arc<SessionRiskTracker> {
        Arc::clone(&self.inner.session_risk)
    }

    /// Returns the Apollo APQ [`OmniPersistedOpStore`].
    #[must_use]
    pub fn persisted_ops(&self) -> Arc<OmniPersistedOpStore> {
        Arc::clone(&self.inner.persisted_ops)
    }

    /// Registers a persisted GraphQL operation (strictly gated to `host:desktop` AdminSchema callers).
    pub fn register_persisted_operation(
        &self,
        ctx: &RequestContext,
        document: &str,
    ) -> GapResult<PersistedOperationId> {
        let caller = caller_ctx_from_request(ctx);
        let authz_ctx =
            AuthzContext::from_request(ctx, self.inner.clock.unix_millis(), caller.taint_risk_score);
        self.inner.persisted_ops.register_admin_operation(
            &self.inner.policy,
            self.inner.stores.audit.as_ref(),
            self.inner.clock.as_ref(),
            ctx,
            &authz_ctx,
            document,
        )
    }

    /// Resolves an APQ document by `extensions.persistedQuery.sha256Hash` without registering it.
    #[must_use]
    pub fn resolve_apq_query(&self, extensions: Option<&JsonMap<String, JsonValue>>) -> Option<String> {
        self.inner
            .persisted_ops
            .resolve_request(None, extensions)
            .ok()
            .map(|r| r.query)
    }

    /// Registers a gateway hook invoked when `gap.cancelTask(id)` runs so external
    /// connector background tasks (e.g. `MediaConnector` `yt-dlp` downloads) abort cleanly.
    pub fn set_media_cancel_hook(&self, hook: Option<MediaCancelHook>) {
        if let Ok(mut guard) = self.inner.media_cancel_hook.write() {
            *guard = hook;
        }
    }

    /// Executes an ordered multi-step saga with automatic `@compensate` reverse rollback on failure.
    pub async fn execute_saga(
        &self,
        ctx: &RequestContext,
        saga_id: impl Into<String>,
        branch: &str,
        steps: &[SagaStep],
        connector_supports_idempotency: bool,
    ) -> GapResult<SagaOutcome> {
        let mutator = self.mutator_for_branch(branch)?;
        let caller_ctx = caller_ctx_from_request(ctx);
        let authz_context = AuthzContext::from_request(
            ctx,
            self.inner.clock.unix_millis(),
            caller_ctx.taint_risk_score,
        );
        let saga_ctx = SagaRunContext {
            saga_id: saga_id.into(),
            tenant_scope: ctx.tenant_scope(),
            tenant: ctx.tenant.clone(),
            principal: ctx.principal.clone(),
            delegators: Vec::new(),
            authz_context,
            auto_approve_policies: Some(Arc::clone(&self.inner.auto_approve_policy)),
            connector_supports_idempotency,
            step_deadline_ms: 15_000,
            snapshot: Some(Arc::clone(&ctx.snapshot)),
            cancel: CancellationToken::new(),
        };
        let resolved_steps: Vec<SagaStep> = steps
            .iter()
            .map(|s| {
                let mut cloned = s.clone();
                if cloned.compensate_operation.is_empty() {
                    let bare_op = cloned
                        .operation
                        .split_once('.')
                        .map_or(cloned.operation.as_str(), |(_, r)| r);
                    if let Some(comp) = self.compensate_for_mutation(&cloned.target_branch, bare_op)
                    {
                        cloned.compensate_operation = comp;
                    }
                }
                cloned
            })
            .collect();
        let affected_branches: Vec<String> = resolved_steps
            .iter()
            .map(|s| s.target_branch.clone())
            .collect();
        let runner = Arc::clone(&self.inner.saga_runner);
        let outcome = OMNI_CALLER_CTX
            .scope(caller_ctx, async move {
                runner
                    .run(saga_ctx, &resolved_steps, mutator.as_ref())
                    .await
            })
            .await;
        if let Ok(bid) = BranchId::new(branch) {
            self.invalidate_response_cache_branch(&bid);
        }
        for step_branch in &affected_branches {
            if let Ok(bid) = BranchId::new(step_branch) {
                self.invalidate_response_cache_branch(&bid);
            }
        }
        outcome
    }

    /// Streams GraphQL execution frames for `/graphql/stream` and live `Subscription` operations.
    pub fn execute_stream<'a>(
        &'a self,
        ctx: &'a RequestContext,
        req: GraphqlRequest,
    ) -> Pin<Box<dyn Stream<Item = GraphqlResponse> + Send + 'a>> {
        let generation = ctx.snapshot.generation;
        if ctx.tenant != omni_tenant_id() || ctx.principal.tenant != omni_tenant_id() {
            return Box::pin(stream::once(async move {
                error_graphql_response(
                    generation,
                    GapError::new(ErrorCode::Forbidden, "access denied: invalid tenant"),
                )
            }));
        }
        if ctx.hop > OMNI_MAX_HOPS {
            return Box::pin(stream::once(async move {
                error_graphql_response(
                    generation,
                    GapError::new(
                        ErrorCode::HopLimit,
                        format!(
                            "peer hop count {} exceeds max_hops {} (INV-20)",
                            ctx.hop, OMNI_MAX_HOPS
                        ),
                    ),
                )
            }));
        }

        let resolved = match self
            .inner
            .persisted_ops
            .resolve_request(req.query.as_deref(), Some(&req.extensions))
        {
            Ok(r) => r,
            Err(err) => {
                return Box::pin(stream::once(async move {
                    error_graphql_response(generation, err)
                }));
            }
        };

        let caller_ctx = caller_ctx_from_request(ctx);
        let is_agent = ctx.principal.kind == PrincipalKind::Agent;
        let sanitized_vars = match sanitize_graphql_inputs(
            &caller_ctx,
            is_agent,
            &resolved.query,
            Some(JsonValue::Object(req.variables.clone())),
        ) {
            Ok(v) => v,
            Err(err) => {
                return Box::pin(stream::once(async move {
                    error_graphql_response(generation, err)
                }));
            }
        };

        let base_authz = AuthzContext::from_request(
            ctx,
            self.inner.clock.unix_millis(),
            caller_ctx.taint_risk_score,
        );
        let visibility = OmniVisibility::new(
            Arc::clone(&self.inner.policy),
            Arc::clone(&ctx.snapshot),
            ctx.principal.clone(),
            base_authz,
        );
        let validated = match validate_document_with_visibility(
            Valid::assume_valid_ref(ctx.snapshot.schema.as_ref()),
            &resolved.query,
            req.operation_name.as_deref(),
            &sanitized_vars,
            &visibility,
        ) {
            Ok(v) => v,
            Err(errs) => {
                let mut resp = errors_graphql_response(generation, errs);
                self.finalize_response_errors(&visibility, &mut resp);
                return Box::pin(stream::once(async move { resp }));
            }
        };

        let is_subscription = validated
            .operation()
            .is_some_and(|op| op.operation_type == OperationType::Subscription);

        if is_subscription {
            let Some(op) = validated.operation() else {
                return Box::pin(stream::once(async move {
                    error_graphql_response(
                        generation,
                        GapError::new(ErrorCode::ValidationError, "missing subscription operation"),
                    )
                }));
            };
            let (authz_ctx, _taint) = evaluate_operation_session_risk(
                &self.inner.session_risk,
                ctx,
                &caller_ctx,
                self.inner.clock.unix_millis(),
                op,
                &validated,
            );
            exec_subscription_stream(self, ctx, caller_ctx, validated, sanitized_vars, authz_ctx)
        } else {
            let single_req = GraphqlRequest {
                query: Some(resolved.query),
                operation_name: req.operation_name,
                variables: sanitized_vars,
                extensions: req.extensions,
            };
            Box::pin(stream::once(self.execute(ctx, single_req)))
        }
    }

    /// Builds a [`RequestContext`] from verified `OmniCallerCtx` bound to the current pinned snapshot.
    #[must_use]
    pub fn build_request_context(&self, caller: &OmniCallerCtx, is_agent: bool) -> RequestContext {
        let snap = self.pin_snapshot();
        if is_agent {
            caller.into_agent_request_context(None, snap)
        } else {
            caller.into_request_context(snap)
        }
    }

    /// Returns the registered [`MutationTarget`] for `branch_id`.
    pub fn mutator_for_branch(&self, branch_id: &str) -> GapResult<Arc<dyn MutationTarget>> {
        let catalog = self
            .inner
            .catalog
            .read()
            .map_err(|_| GapError::new(ErrorCode::Internal, "catalog lock poisoned"))?;
        catalog
            .branches
            .get(&BranchId::new(branch_id)?)
            .map(|b| Arc::clone(&b.mutator))
            .ok_or_else(|| {
                GapError::new(
                    ErrorCode::UnknownField,
                    format!("mutation target branch `{branch_id}` is not registered"),
                )
            })
    }

    pub(crate) fn task_target_for_branch(
        &self,
        branch_id: &str,
    ) -> GapResult<Arc<dyn BranchTaskTarget>> {
        let catalog = self
            .inner
            .catalog
            .read()
            .map_err(|_| GapError::new(ErrorCode::Internal, "catalog lock poisoned"))?;
        catalog
            .branches
            .get(&BranchId::new(branch_id)?)
            .map(|b| Arc::clone(&b.task_target))
            .ok_or_else(|| {
                GapError::new(
                    ErrorCode::UnknownField,
                    format!("task target branch `{branch_id}` is not registered"),
                )
            })
    }

    /// Resolves the `@compensate(with: "...")` operation name for `(branch_id, op_name)`.
    #[must_use]
    pub fn compensate_for_mutation(&self, branch_id: &str, op_name: &str) -> Option<String> {
        if let Ok(catalog) = self.inner.catalog.read() {
            if let Ok(bid) = BranchId::new(branch_id) {
                if let Some(comp) = catalog
                    .branches
                    .get(&bid)
                    .and_then(|b| b.compensate_ops.get(op_name).cloned())
                {
                    return Some(comp);
                }
            }
        }
        let snap = self.pin_snapshot();
        let mut_root = snap.schema.root_operation(OperationType::Mutation)?;
        let ExtendedType::Object(mut_obj) = snap.schema.types.get(mut_root.as_str())? else {
            return None;
        };
        let field_def = mut_obj.fields.get(op_name)?;
        for dir in &field_def.directives {
            if dir.name.as_str() == "compensate" {
                if let Some(arg) = dir.arguments.iter().find(|a| a.name.as_str() == "with") {
                    if let ast::Value::String(op_ref) = &*arg.value {
                        let cleaned = op_ref.trim();
                        if !cleaned.is_empty() {
                            return Some(cleaned.to_owned());
                        }
                    }
                }
            }
        }
        None
    }

    /// Convenience helper storing a memory node in `{gap_dir}/context.db` under `ScopeSpec::Private`
    /// (or any scope), optionally linking `SUPERSEDES` to `supersedes_node_id`.
    pub fn upsert_memory_node(
        &self,
        ctx: &RequestContext,
        node_type: &str,
        label: impl Into<String>,
        props: JsonMap<String, JsonValue>,
        scope: ScopeSpec,
        supersedes_node_id: Option<&str>,
    ) -> GapResult<NodeId> {
        let caller = store_caller_from_principal(&ctx.principal);
        let tenant = ctx.tenant_scope();
        let node = NewNode {
            id: None,
            node_type: NodeType::new(node_type).map_err(|e| e.into_gap_error("memory-node-type"))?,
            label: label.into(),
            summary: None,
            props,
            scope,
            provenance: Provenance::new(format!("omni-music:{}", ctx.principal.id)),
        };

        if let Some(old_raw) = supersedes_node_id {
            let old_id = NodeId::new(old_raw).map_err(|e| e.into_gap_error("supersedes-id"))?;
            let new_id = self
                .inner
                .stores
                .context
                .put_node(&tenant, &caller, node)
                .map_err(|e| e.into_gap_error("put-memory-node"))?;
            let edge = NewEdge {
                id: Some(
                    EdgeId::new(format!("supersedes:{new_id}:{old_id}"))
                        .map_err(|e| e.into_gap_error("edge-id"))?,
                ),
                edge_type: EdgeType::new("SUPERSEDES").map_err(|e| e.into_gap_error("edge-type"))?,
                from: new_id.clone(),
                to: old_id,
                props: JsonMap::new(),
                confidence: Some(1.0),
                resolution: EdgeResolution::Exact,
                provenance: Provenance::new("omni-music:memory"),
            };
            self.inner
                .stores
                .context
                .put_edge(&tenant, &caller, edge)
                .map_err(|e| e.into_gap_error("put-supersedes-edge"))?;
            Ok(new_id)
        } else {
            self.inner
                .stores
                .context
                .put_node(&tenant, &caller, node)
                .map_err(|e| e.into_gap_error("put-memory-node"))
        }
    }
}

impl GraphqlEngine for OmniGapEngine {
    fn execute<'a>(
        &'a self,
        ctx: &'a RequestContext,
        req: GraphqlRequest,
    ) -> BoxFuture<'a, GraphqlResponse> {
        Box::pin(async move { self.execute_internal(ctx, req).await })
    }
}

impl DiscoveryService for OmniGapEngine {
    fn resolve<'a>(
        &'a self,
        ctx: &'a RequestContext,
        req: DiscoveryRequest,
    ) -> BoxFuture<'a, GapResult<DiscoveryResolution>> {
        Box::pin(async move {
            if ctx.hop > OMNI_MAX_HOPS {
                return Err(GapError::new(
                    ErrorCode::HopLimit,
                    format!(
                        "peer hop count {} exceeds max_hops {} (INV-20)",
                        ctx.hop, OMNI_MAX_HOPS
                    ),
                ));
            }
            let svc = self.inner.discovery.load_full();
            let constraints = ResolveConstraints {
                branches: Vec::new(),
                max_side_effect: SideEffectLevel::Irreversible,
                max_candidates: req.top_k.clamp(1, 10),
                budget_tokens: None,
            };
            let detailed = svc.resolve_detailed(ctx, constraints, &req.intent).await?;
            Ok(detailed.into_core_resolution())
        })
    }
}

fn build_discovery_service(
    router: Arc<dyn RoutingModel>,
    embedder: Option<Arc<dyn Embedder>>,
    policy: Arc<CompiledPolicySet>,
    snapshot: Arc<SnapshotHandle>,
) -> RouteDiscoveryService<Arc<dyn RoutingModel>> {
    let cfg = DiscoveryConfig {
        enforce_calibration_for_s1: false,
        ..Default::default()
    };

    let policy_for_vis = Arc::clone(&policy);
    let snapshot_for_vis = Arc::clone(&snapshot);
    RouteDiscoveryService::new(router, embedder, cfg).with_visibility_factory(Arc::new(move |principal| {
        Box::new(PrincipalPolicyVisibility {
            policy: Arc::clone(&policy_for_vis),
            snapshot: Arc::clone(&snapshot_for_vis),
            principal: principal.clone(),
        })
    }))
}

struct PrincipalPolicyVisibility {
    policy: Arc<CompiledPolicySet>,
    snapshot: Arc<SnapshotHandle>,
    principal: Principal,
}

impl PrincipalPolicyVisibility {
    fn evaluator(&self) -> OmniVisibility {
        OmniVisibility::new(
            Arc::clone(&self.policy),
            self.snapshot.pin(),
            self.principal.clone(),
            AuthzContext::minimal(omni_tenant_id()),
        )
    }
}

impl Visibility for PrincipalPolicyVisibility {
    fn can_see_type(&self, type_name: &str) -> bool {
        self.evaluator().can_see_type(type_name)
    }

    fn can_see_field(&self, parent_type: &str, field_name: &str) -> bool {
        self.evaluator().can_see_field(parent_type, field_name)
    }

    fn has_admin_schema(&self) -> bool {
        self.evaluator().has_admin_schema()
    }
}

struct BuiltinRootCall<'a> {
    ctx: &'a RequestContext,
    caller_ctx: &'a OmniCallerCtx,
    validated: &'a ValidatedOperation,
    variables: &'a JsonMap<String, JsonValue>,
    req_extensions: &'a JsonMap<String, JsonValue>,
    is_outer_registered: bool,
    visibility: &'a OmniVisibility,
    authz_ctx: &'a AuthzContext,
}

impl OmniGapEngine {
    async fn execute_internal(&self, ctx: &RequestContext, req: GraphqlRequest) -> GraphqlResponse {
        let generation = ctx.snapshot.generation;
        if ctx.tenant != omni_tenant_id() || ctx.principal.tenant != omni_tenant_id() {
            return error_graphql_response(
                generation,
                GapError::new(ErrorCode::Forbidden, "access denied: invalid tenant"),
            );
        }

        if ctx.hop > OMNI_MAX_HOPS {
            return error_graphql_response(
                generation,
                GapError::new(
                    ErrorCode::HopLimit,
                    format!(
                        "peer hop count {} exceeds max_hops {} (INV-20)",
                        ctx.hop, OMNI_MAX_HOPS
                    ),
                ),
            );
        }

        let resolved = match self
            .inner
            .persisted_ops
            .resolve_request(req.query.as_deref(), Some(&req.extensions))
        {
            Ok(r) => r,
            Err(err) => return error_graphql_response(generation, err),
        };
        let query_text = resolved.query.as_str();

        let caller_ctx = caller_ctx_from_request(ctx);
        let is_agent = ctx.principal.kind == PrincipalKind::Agent;

        // Guardrail 4: Enforce C1 & C2 BEFORE planning or execution!
        let sanitized_vars = match sanitize_graphql_inputs(
            &caller_ctx,
            is_agent,
            query_text,
            Some(JsonValue::Object(req.variables.clone())),
        ) {
            Ok(v) => v,
            Err(err) => return error_graphql_response(generation, err),
        };

        let now_ms = self.inner.clock.unix_millis();

        // GAP v2.2.0 (`Milestone M23 + M22 + v2.1.1`, building on `RUN-108`) Pre-Parse ResponseCache Fast-Path: bypass AST parsing and Cedar
        // surface construction on repeated clean read-only queries with matching tenant, snapshot
        // generation, Cedar policy version, pre-execution visibility digest, and variables.
        let resp_cache = self.inner.response_cache.load();
        let mut pre_parse_key: Option<PreParseFastPathKey> = None;
        if resp_cache.is_enabled()
            && !request_wants_execution_receipt(&req.extensions)
            && ctx.idempotency_key.is_none()
            && caller_ctx.taint_risk_score < RULE_OF_TWO_HIGH_RISK_SCORE
        {
            let is_agent_or_service = matches!(
                ctx.principal.kind,
                PrincipalKind::Agent | PrincipalKind::Service
            );
            let session_ctx_id = if is_agent_or_service {
                Some(derive_session_context_id(ctx, &caller_ctx))
            } else {
                None
            };
            let mut peek_authz_ctx = if let Some(ref cid) = session_ctx_id {
                let (peek, _) = self.inner.session_risk.authz_context_for_principal(
                    &ctx.principal,
                    cid,
                    ActionRiskContribution::default(),
                    false,
                );
                peek
            } else {
                AuthzContext::from_request(ctx, now_ms, caller_ctx.taint_risk_score)
            };
            peek_authz_ctx.risk_score = peek_authz_ctx.risk_score.max(caller_ctx.taint_risk_score);
            if !peek_authz_ctx.tainted_dataflow {
                let fp_key = PreParseFastPathKey {
                    tenant: ctx.tenant.clone(),
                    snapshot_gen: generation,
                    policy_version: self.inner.policy.policy_version_u64(),
                    caller_pre_vis_hash: compute_pre_execution_visibility_hash(
                        &ctx.principal,
                        &peek_authz_ctx,
                        true,
                        false,
                    ),
                    doc_blake3: *blake3::hash(query_text.as_bytes()).as_bytes(),
                    operation_name: req.operation_name.clone(),
                    canonical_variables_hash: canonical_variables_hash(&sanitized_vars),
                    ext_tokens_estimate: false,
                    transport_origin: transport_origin_label(&ctx.principal, false, false),
                    operation_mode: OperationMode::Hybrid,
                    is_registered: resolved.is_registered,
                };
                if let Some(entry) = resp_cache.get_fast_path(&fp_key) {
                    if entry.accesses_sensitive {
                        if let Some(ref cid) = session_ctx_id {
                            let _ = self.inner.session_risk.authz_context_for_principal(
                                &ctx.principal,
                                cid,
                                ActionRiskContribution {
                                    accesses_sensitive: true,
                                    ..Default::default()
                                },
                                true,
                            );
                        }
                    }
                    let mut exts = JsonMap::new();
                    exts.insert(
                        "gap".to_owned(),
                        json!({
                            "generation": entry.response.extensions.generation,
                            "cost": {
                                "planned": entry.response.extensions.cost.planned,
                                "actual": entry.response.extensions.cost.actual,
                            },
                            "partial": false,
                            "planCache": "bypass",
                            "responseCache": "hit",
                            "fastPath": "pre_parse",
                        }),
                    );
                    return GraphqlResponse {
                        data: entry.response.data.clone(),
                        errors: Vec::new(),
                        extensions: exts,
                    };
                }
                pre_parse_key = Some(fp_key);
            }
        }

        let base_authz_ctx =
            AuthzContext::from_request(ctx, now_ms, caller_ctx.taint_risk_score);
        let base_visibility = OmniVisibility::new(
            Arc::clone(&self.inner.policy),
            Arc::clone(&ctx.snapshot),
            ctx.principal.clone(),
            base_authz_ctx,
        );

        let validated = match validate_document_with_visibility(
            Valid::assume_valid_ref(ctx.snapshot.schema.as_ref()),
            query_text,
            req.operation_name.as_deref(),
            &sanitized_vars,
            &base_visibility,
        ) {
            Ok(v) => v,
            Err(errs) => {
                let mut resp = errors_graphql_response(generation, errs);
                self.finalize_response_errors(&base_visibility, &mut resp);
                return resp;
            }
        };

        let Some(op) = validated.operation() else {
            return error_graphql_response(
                generation,
                GapError::new(ErrorCode::ValidationError, "missing target operation"),
            );
        };

        let (authz_ctx, taint_summary) = evaluate_operation_session_risk(
            &self.inner.session_risk,
            ctx,
            &caller_ctx,
            now_ms,
            op,
            &validated,
        );
        let visibility = OmniVisibility::new(
            Arc::clone(&self.inner.policy),
            Arc::clone(&ctx.snapshot),
            ctx.principal.clone(),
            authz_ctx.clone(),
        );

        let (split_res, has_intro, target_op_fallback) = {
            let split = split_introspection_from_operation(&validated);
            let h = split.as_ref().is_ok_and(|(_, has_intro)| *has_intro);
            (split, h, op)
        };
        let _ = (has_intro, target_op_fallback);

        let (mut resp, branch_op_opt) = if !visibility.has_admin_schema()
            && has_schema_introspection_fields(&validated)
        {
            (
                error_graphql_response(
                    generation,
                    GapError::new(
                        ErrorCode::Forbidden,
                        "GraphQL schema introspection is disabled for this caller",
                    ),
                ),
                None,
            )
        } else {
            // Scope `OMNI_CALLER_CTX` across the ENTIRE execution pipeline (Query, Mutation, Join, Task).
            OMNI_CALLER_CTX
                .scope(caller_ctx.clone(), async {
                    match split_res {
                        Err(err) => (error_graphql_response(generation, err), None),
                        Ok((None, true)) => (
                            self.exec_introspection_selections(ctx, &validated, &visibility),
                            None,
                        ),
                        Ok((branch_op_opt, has_intro)) => {
                            let target_validated = branch_op_opt.as_ref().unwrap_or(&validated);
                            let target_op = target_validated.operation().unwrap_or(op);
                            let mut base_resp = if op_touches_builtin_root(target_op) {
                                self.exec_builtin_root(BuiltinRootCall {
                                    ctx,
                                    caller_ctx: &caller_ctx,
                                    validated: target_validated,
                                    variables: &sanitized_vars,
                                    req_extensions: &req.extensions,
                                    is_outer_registered: resolved.is_registered,
                                    visibility: &visibility,
                                    authz_ctx: &authz_ctx,
                                })
                                .await
                            } else {
                                match target_op.operation_type {
                                    OperationType::Query => {
                                        let fp_for_query = if has_intro {
                                            None
                                        } else {
                                            pre_parse_key.take()
                                        };
                                        self.exec_query_with_joins(
                                            ctx,
                                            query_text,
                                            req.operation_name.as_deref(),
                                            target_validated,
                                            &sanitized_vars,
                                            &req.extensions,
                                            &authz_ctx,
                                            fp_for_query,
                                            taint_summary.sensitive_access,
                                        )
                                        .await
                                    }
                                    OperationType::Mutation => {
                                        self.exec_mutation_pipeline(
                                            ctx,
                                            &req,
                                            target_validated,
                                            &sanitized_vars,
                                            &authz_ctx,
                                        )
                                        .await
                                    }
                                    OperationType::Subscription => error_graphql_response(
                                        generation,
                                        GapError::new(
                                            ErrorCode::UnsupportedFeature,
                                            "subscriptions are served via execute_stream",
                                        ),
                                    ),
                                }
                            };
                            if has_intro {
                                match execute_introspection_selections(
                                    ctx.snapshot.schema.as_ref(),
                                    &validated,
                                    &visibility,
                                ) {
                                    Ok(intro_map) => {
                                        let target = base_resp
                                            .data
                                            .get_or_insert_with(|| JsonValue::Object(JsonMap::new()));
                                        if let Some(obj) = target.as_object_mut() {
                                            obj.extend(intro_map);
                                        }
                                    }
                                    Err(err) => {
                                        base_resp.errors.push(err);
                                    }
                                }
                            }
                            (base_resp, branch_op_opt)
                        }
                    }
                })
                .await
        };

        self.finalize_response_errors(&visibility, &mut resp);
        let parsed_proof = parse_approval_proof_from_extensions(&req.extensions);
        let receipt_validated = branch_op_opt.as_ref().unwrap_or(&validated);
        let receipt_op = receipt_validated.operation().unwrap_or(op);
        attach_signed_execution_receipt(
            ReceiptAttachInput {
                engine: self,
                ctx,
                req_extensions: &req.extensions,
                query_text,
                variables: &sanitized_vars,
                op: Some(receipt_op),
                validated: Some(receipt_validated),
                taint_summary,
                approval_proof: parsed_proof.as_ref(),
            },
            &mut resp,
        );
        resp
    }

    fn finalize_response_errors(&self, visibility: &OmniVisibility, resp: &mut GraphqlResponse) {
        if resp.errors.is_empty() {
            return;
        }
        let scrub_suggestions = !visibility.has_admin_schema();
        let redactor = &self.inner.redactor;
        resp.errors = std::mem::take(&mut resp.errors)
            .into_iter()
            .map(|err| {
                let err = if scrub_suggestions {
                    scrub_gap_error_suggestions(err)
                } else {
                    err
                };
                let scrubbed = redactor.redact_error_message(err.message());
                if scrubbed == err.message() {
                    err
                } else {
                    let mut out = GapError::new(err.extensions.code, scrubbed);
                    out.locations = err.locations;
                    out.path = err.path;
                    out.extensions = err.extensions;
                    out
                }
            })
            .collect();
    }

    fn exec_introspection_selections(
        &self,
        ctx: &RequestContext,
        validated: &ValidatedOperation,
        visibility: &OmniVisibility,
    ) -> GraphqlResponse {
        match execute_introspection_selections(ctx.snapshot.schema.as_ref(), validated, visibility) {
            Ok(intro_map) => {
                let mut exts = JsonMap::new();
                exts.insert(
                    "gap".to_owned(),
                    json!({ "generation": ctx.snapshot.generation, "partial": false }),
                );
                GraphqlResponse {
                    data: Some(JsonValue::Object(intro_map)),
                    errors: Vec::new(),
                    extensions: exts,
                }
            }
            Err(err) => error_graphql_response(ctx.snapshot.generation, err),
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn exec_query_with_joins(
        &self,
        ctx: &RequestContext,
        query_text: &str,
        operation_name: Option<&str>,
        validated: &ValidatedOperation,
        variables: &JsonMap<String, JsonValue>,
        req_extensions: &JsonMap<String, JsonValue>,
        authz_ctx: &AuthzContext,
        pre_parse_key: Option<PreParseFastPathKey>,
        accesses_sensitive: bool,
    ) -> GraphqlResponse {
        let generation = ctx.snapshot.generation;
        let doc_hash = blake3_hash(query_text.as_bytes());
        let plan_cfg = PlanConfig {
            limits: self.inner.limits_config.clone(),
            ..PlanConfig::default()
        };

        let cached = match self.inner.plan_cache.get_or_plan(
            &ctx.snapshot,
            doc_hash,
            validated,
            &plan_cfg,
        ) {
            Ok(c) => c,
            Err(err) => return error_graphql_response(generation, err),
        };

        // 1. Build full TouchedPlanSurface (including joined RHS fields!) and run Cedar Authz.
        let surface =
            build_touched_surface(&ctx.request_id.to_string(), &ctx.snapshot, &cached.plan);
        let authz_report = authorize_plan_surface(
            &self.inner.policy,
            &ctx.principal,
            &[],
            &surface,
            authz_ctx,
            QueryDenyPolicy::NullWithError,
            Some(self.inner.decision_log.as_ref()),
        );

        if !authz_report.allowed_execution {
            let err = authz_report
                .document_error
                .unwrap_or_else(|| GapError::new(ErrorCode::Forbidden, "access denied"));
            return error_graphql_response(generation, err);
        }

        let resp_cache = self.inner.response_cache.load();
        let cache_state = if resp_cache.is_enabled() {
            let mut touched_branches = BTreeSet::new();
            let mut branch_trust_tiers = Vec::new();
            for tf in &surface.fields {
                if let Ok(bid) = BranchId::new(&tf.resource.branch) {
                    touched_branches.insert(bid);
                }
                branch_trust_tiers.push(tf.resource.trust);
            }
            let request_receipt = request_wants_execution_receipt(req_extensions);
            let authz_outcome = AuthzOutcome {
                report: Some(authz_report.clone()),
                surface_fields: Vec::new(),
                authz_context: authz_ctx.clone(),
                policy: Some(Arc::clone(&self.inner.policy)),
                dispatch_kind: OperationDispatchKind::StandardQuery,
            };
            let cache_key = ResponseCacheKey {
                tenant: ctx.tenant.clone(),
                snapshot_gen: generation,
                policy_version: authz_report.policy_version_u64,
                principal_visibility_hash: compute_principal_visibility_hash(
                    &ctx.principal,
                    authz_ctx,
                    &authz_outcome,
                ),
                operation_hash: omni_query_operation_hash(&doc_hash, &cached.plan, operation_name),
                canonical_variables_hash: canonical_variables_hash(variables),
                transport_origin: transport_origin_label(&ctx.principal, false, false),
            };
            let pre_epochs = resp_cache.capture_branch_epochs(&ctx.tenant, touched_branches.iter());
            let eligible = !request_receipt
                && !authz_ctx.tainted_dataflow
                && !branch_trust_tiers.contains(&TrustTier::T2);
            if eligible {
                if let Some(hit) = resp_cache.get(&cache_key) {
                    let mut exts = JsonMap::new();
                    exts.insert(
                        "gap".to_owned(),
                        json!({
                            "generation": hit.extensions.generation,
                            "cost": {
                                "planned": hit.extensions.cost.planned,
                                "actual": hit.extensions.cost.actual,
                            },
                            "partial": false,
                            "planCache": cached.status.as_str(),
                            "responseCache": "hit",
                        }),
                    );
                    return GraphqlResponse {
                        data: hit.data,
                        errors: Vec::new(),
                        extensions: exts,
                    };
                }
            }
            Some((
                cache_key,
                pre_epochs,
                ResponseCacheEntryMeta {
                    op_kind: OpKind::Query,
                    branches: touched_branches,
                    branch_trust_tiers,
                    tainted: authz_ctx.tainted_dataflow,
                    request_receipt,
                    byte_len: None,
                },
                eligible,
            ))
        } else {
            None
        };

        // 2. Partition cross-branch @join fields out of LHS PlanNodes while preserving required LHS join keys,
        //    and prune root fetches denied with `NullWithError` before calling connectors.
        let (lhs_plan, join_specs, denied_null_roots) =
            split_joins_from_plan(&cached.plan, &ctx.snapshot, &authz_report, variables);

        // 3. Execute LHS fetches via ExecLayer.
        let mut lhs_fetch_ops = Vec::new();
        collect_fetch_ops(&lhs_plan.root, &mut lhs_fetch_ops);
        let registry = self.inner.registry_handle.current();
        let exec_layer = ExecLayer::new(registry).with_clock(Arc::clone(&self.inner.clock));
        let deadline = TokioInstant::now() + Duration::from_secs(30);
        let exec_req = ExecRequest::new(Arc::clone(&ctx.snapshot), Arc::new(lhs_plan), deadline)
            .with_variables(variables.clone());

        let mut exec_resp = exec_layer.execute(exec_req).await;
        let mut data = exec_resp.data.unwrap_or(JsonValue::Null);
        if let Some(obj) = data.as_object_mut() {
            if let Some(q_root) = ctx.snapshot.schema.root_operation(OperationType::Query) {
                if let Some(ExtendedType::Object(q_obj)) =
                    ctx.snapshot.schema.types.get(q_root.as_str())
                {
                    for (resp_key, op_name) in lhs_fetch_ops {
                        if let Some(fdef) = q_obj.fields.get(op_name.as_str()) {
                            if let Some(existing) = obj.remove(&resp_key) {
                                let coerced = coerce_value_to_graphql_type(
                                    &ctx.snapshot.schema,
                                    &fdef.ty,
                                    existing,
                                );
                                obj.insert(resp_key, coerced);
                            }
                        }
                    }
                }
            }
            for root_key in &denied_null_roots {
                obj.insert(root_key.clone(), JsonValue::Null);
            }
        } else if !denied_null_roots.is_empty() {
            let mut obj = JsonMap::new();
            for root_key in &denied_null_roots {
                obj.insert(root_key.clone(), JsonValue::Null);
            }
            data = JsonValue::Object(obj);
        }

        // 4. Execute cross-branch joins via gap_exec::join::execute_foreach_join.
        let cancel = CancellationToken::new();
        let mut denied_errors = Vec::new();
        for spec in join_specs {
            if let Err(err) = self
                .apply_join_spec(
                    ctx,
                    &spec,
                    variables,
                    &mut data,
                    &mut denied_errors,
                    &cancel,
                )
                .await
            {
                return error_graphql_response(generation, err);
            }
        }

        // 5. Apply `NullWithError` and `RedactedPii` field decisions AFTER joins, recursively through lists.
        for dec in &authz_report.field_decisions {
            if dec.outcome == FieldDecisionOutcome::NullWithError {
                set_value_at_dot_path(&mut data, &dec.path, JsonValue::Null, false);
                if let Some(ref e) = dec.client_error {
                    denied_errors.push(e.clone());
                }
            } else if dec.outcome == FieldDecisionOutcome::RedactedPii {
                set_value_at_dot_path(
                    &mut data,
                    &dec.path,
                    JsonValue::String("***".to_owned()),
                    true,
                );
            }
        }

        let mut errors: Vec<GapError> = exec_resp
            .errors
            .drain(..)
            .map(|e| GapError::new(e.extensions.code, e.message))
            .collect();
        errors.extend(denied_errors);

        let partial = !errors.is_empty() || exec_resp.extensions.partial;
        let cost = CostSummary {
            planned: exec_resp.extensions.cost.planned,
            actual: exec_resp.extensions.cost.actual,
        };
        let mut gap_ext = json!({
            "generation": exec_resp.extensions.generation,
            "cost": {
                "planned": cost.planned,
                "actual": cost.actual,
            },
            "partial": partial,
            "planCache": cached.status.as_str(),
        });

        if let Some((cache_key, pre_epochs, entry_meta, eligible)) = cache_state {
            if let Some(obj) = gap_ext.as_object_mut() {
                obj.insert(
                    "responseCache".to_owned(),
                    JsonValue::String(if eligible { "miss" } else { "skip" }.to_owned()),
                );
            }
            if eligible && errors.is_empty() && !partial {
                let cacheable = ExecResponse {
                    data: Some(data.clone()),
                    errors: Vec::new(),
                    extensions: GapExtensions {
                        generation: exec_resp.extensions.generation,
                        cost,
                        partial: false,
                        receipt: None,
                        provenance: Vec::new(),
                    },
                };
                let _ = resp_cache.insert_if_cacheable(
                    cache_key,
                    &cacheable,
                    &entry_meta,
                    Some(&pre_epochs),
                );
                if let Some(fp_key) = pre_parse_key {
                    if let Ok(encoded) = serde_json::to_vec(&cacheable) {
                        let _ = resp_cache.insert_fast_path_if_cacheable(
                            fp_key,
                            &cacheable,
                            Bytes::from(encoded),
                            false,
                            cost.planned,
                            accesses_sensitive,
                            None,
                            &entry_meta,
                            Some(&pre_epochs),
                        );
                    }
                }
            }
        }

        let mut exts = JsonMap::new();
        exts.insert("gap".to_owned(), gap_ext);

        GraphqlResponse {
            data: Some(data),
            errors,
            extensions: exts,
        }
    }

    async fn apply_join_spec(
        &self,
        ctx: &RequestContext,
        spec: &ExtractedJoinSpec,
        variables: &JsonMap<String, JsonValue>,
        data: &mut JsonValue,
        errors_out: &mut Vec<GapError>,
        cancel: &CancellationToken,
    ) -> GapResult<()> {
        let Some(root_val) = data.get_mut(&spec.root_response_key) else {
            return Ok(());
        };
        if root_val.is_null() {
            return Ok(());
        }

        let mut lhs_rows = Vec::new();
        collect_lhs_at_path(root_val, &spec.lhs_path, &mut lhs_rows);
        if lhs_rows.is_empty() {
            return Ok(());
        }
        let was_flat_single = spec.lhs_path.is_empty() && root_val.is_object();

        let target_branch_id = spec.edge.target_operation.branch().clone();
        let target_branch = ctx
            .snapshot
            .branches
            .values()
            .find(|b| b.id == target_branch_id)
            .ok_or_else(|| {
                GapError::new(
                    ErrorCode::BranchError,
                    format!("join target branch `{target_branch_id}` missing from snapshot"),
                )
            })?;

        let registry = self.inner.registry_handle.current();
        let keys: Vec<ExecJoinKeyPair> = spec
            .edge
            .keys
            .iter()
            .map(|k| ExecJoinKeyPair {
                from: k.source_field.clone(),
                to: k.target_argument.clone(),
            })
            .collect();
        let cardinality = match spec.edge.cardinality {
            gap_core::joingraph::JoinCardinality::OneToOne => ExecJoinCardinality::OneToOne,
            gap_core::joingraph::JoinCardinality::ManyToOne => ExecJoinCardinality::ManyToOne,
            gap_core::joingraph::JoinCardinality::OneToMany
            | gap_core::joingraph::JoinCardinality::ManyToMany => ExecJoinCardinality::OneToMany,
        };

        let mut cfg = JoinExecConfig::with_defaults(
            target_branch_id.as_str(),
            spec.field_response_key.clone(),
            cardinality,
            keys,
        );
        cfg.branch_max_batch_size =
            usize::try_from(target_branch.limits.max_batch_size).unwrap_or(100).max(1);
        cfg.branch_max_in_flight =
            usize::try_from(target_branch.limits.max_in_flight).unwrap_or(16).max(1);
        cfg.on_error = JoinErrorMode::Partial;

        let fetcher = BranchJoinFetcher {
            registry,
            branch_uid: target_branch.uid,
            tenant_id: ctx.snapshot.tenant_id.as_str().to_owned(),
            request_id: ctx.request_id.to_string(),
            generation: ctx.snapshot.generation,
            hop_count: u32::from(ctx.hop),
            trace_path: ctx.trace.path.clone(),
            target_operation: spec.edge.target_operation.name().to_owned(),
            rhs_key_fields: spec
                .edge
                .keys
                .iter()
                .map(|k| k.target_argument.clone())
                .collect(),
            selection: spec.rhs_selection.clone(),
            schema: Arc::clone(&ctx.snapshot.schema),
            rhs_elem_type: spec.rhs_elem_type.clone(),
            timeout: Duration::from_millis(u64::from(target_branch.limits.timeout_ms.max(100))),
        };

        let joined = execute_foreach_join(lhs_rows, &cfg, &fetcher, None, cancel).await?;
        for join_err in joined.errors {
            errors_out.push(GapError::new(join_err.code, join_err.message));
        }

        let mut stitched_rows = joined.rows;
        for row in &mut stitched_rows {
            if let Some(obj) = row.as_object_mut() {
                for temp_key in &spec.injected_helper_keys {
                    obj.remove(temp_key);
                }
                if !spec.rhs_selection.is_empty() {
                    if let Some(stitched) = obj.get_mut(&spec.field_response_key) {
                        let raw_stitched = std::mem::replace(stitched, JsonValue::Null);
                        *stitched = project_join_selection_value(
                            &ctx.snapshot.schema,
                            spec.rhs_elem_type.as_ref(),
                            raw_stitched,
                            &spec.rhs_selection,
                            variables,
                        );
                    }
                }
            }
        }

        if spec.lhs_path.is_empty() {
            if was_flat_single {
                *root_val = stitched_rows.into_iter().next().unwrap_or(JsonValue::Null);
            } else {
                *root_val = JsonValue::Array(stitched_rows);
            }
        } else {
            let mut stitched_deque = std::collections::VecDeque::from(stitched_rows);
            write_lhs_at_path(root_val, &spec.lhs_path, &mut stitched_deque);
        }
        Ok(())
    }

    async fn exec_mutation_pipeline(
        &self,
        ctx: &RequestContext,
        req: &GraphqlRequest,
        validated: &ValidatedOperation,
        variables: &JsonMap<String, JsonValue>,
        base_authz_ctx: &AuthzContext,
    ) -> GraphqlResponse {
        let generation = ctx.snapshot.generation;
        let Some(op) = validated.operation() else {
            return error_graphql_response(
                generation,
                GapError::new(ErrorCode::ValidationError, "missing mutation operation"),
            );
        };

        let Some(mut_root) = ctx.snapshot.schema.root_operation(OperationType::Mutation) else {
            return error_graphql_response(
                generation,
                GapError::new(ErrorCode::UnsupportedFeature, "schema defines no Mutation root"),
            );
        };

        let mut fields = Vec::new();
        let mut visiting = BTreeSet::new();
        if let Err(err) = collect_exec_fields(
            &validated.document,
            &op.selection_set.selections,
            &mut visiting,
            &mut fields,
        ) {
            return error_graphql_response(generation, err);
        }

        let global_idem_key = req
            .extensions
            .get("gap")
            .and_then(|g| g.get("idempotencyKey"))
            .and_then(JsonValue::as_str)
            .map(str::to_owned);
        let parsed_approval_proof = parse_approval_proof_from_extensions(&req.extensions);

        let mut data_map = JsonMap::new();
        let mut errors = Vec::new();
        let mut pending_approvals: Vec<JsonValue> = Vec::new();
        let mut last_replayed = false;

        for field in fields {
            let field_name = field.name.as_str();
            let resp_key = field.alias.as_ref().unwrap_or(&field.name).as_str();
            let coord = FieldCoordinate::new("Mutation", field_name);

            let Some(branch_uid) = ctx.snapshot.ownership.owner(&coord) else {
                errors.push(GapError::new(
                    ErrorCode::UnknownField,
                    format!("mutation field `Mutation.{field_name}` has no owning branch"),
                ));
                data_map.insert(resp_key.to_owned(), JsonValue::Null);
                continue;
            };
            let Some(branch_desc) = ctx.snapshot.branches.get(&branch_uid) else {
                errors.push(GapError::new(
                    ErrorCode::BranchError,
                    format!("branch `{branch_uid}` missing from snapshot"),
                ));
                data_map.insert(resp_key.to_owned(), JsonValue::Null);
                continue;
            };

            let branch_id = branch_desc.id.as_str();
            let mutator = match self.mutator_for_branch(branch_id) {
                Ok(m) => m,
                Err(err) => {
                    errors.push(err);
                    data_map.insert(resp_key.to_owned(), JsonValue::Null);
                    continue;
                }
            };

            let mut args_json = match resolve_field_arguments_json(field, variables) {
                Ok(a) => JsonValue::Object(a),
                Err(err) => {
                    errors.push(err);
                    data_map.insert(resp_key.to_owned(), JsonValue::Null);
                    continue;
                }
            };
            let caller_is_desktop = OMNI_CALLER_CTX
                .try_with(|c| c.is_trusted_desktop())
                .unwrap_or(false)
                && ctx.principal.kind != PrincipalKind::Agent;
            if !caller_is_desktop {
                strip_c1_keys_from_json_value(&mut args_json);
            }

            let op_desc = branch_desc
                .operations
                .iter()
                .find(|o| o.kind == OpKind::Mutation && o.id.name() == field_name);
            let qualified_op = op_desc.map_or_else(
                || format!("{branch_id}.{field_name}"),
                |o| o.id.as_str().to_owned(),
            );
            let schema_side_effect =
                op_desc.map_or(SideEffectLevel::Reversible, |o| o.side_effect.level);
            let is_agent_destructive = ctx.principal.kind == PrincipalKind::Agent
                && DESTRUCTIVE_AGENT_OPERATIONS.contains(&field_name);
            let effective_side_effect = if is_agent_destructive {
                SideEffectLevel::Irreversible
            } else {
                schema_side_effect
            };

            let compensate_op = self.compensate_for_mutation(branch_id, field_name);
            let dry_run = op.directives.has("dryRun") || field.directives.has("dryRun");
            let mut authz_ctx = base_authz_ctx.clone();

            let idem_key = field
                .directives
                .get("idempotencyKey")
                .and_then(|d| {
                    d.arguments
                        .iter()
                        .find(|a| a.name.as_str() == "key")
                        .map(|a| &a.value)
                })
                .and_then(|v| resolve_ast_to_json(v, variables).ok())
                .and_then(|v| v.as_str().map(str::to_owned))
                .or_else(|| global_idem_key.clone())
                .or_else(|| ctx.idempotency_key.as_ref().map(|k| k.as_str().to_owned()));

            // Pre-validate Ed25519 signature (WITHOUT consuming replay guard!) so Cedar only sets
            // `context.approved = true` when a genuinely signed matching ApprovalProof was presented.
            if let Some(ref proof) = parsed_approval_proof {
                let effective_key = idem_key.as_deref().unwrap_or("");
                let args_hash = canonical_args_hash(&qualified_op, &args_json);
                if verify_approval_proof_v2(
                    &self.inner.stores.approval_verifying_key,
                    proof,
                    ctx.tenant_scope().tenant().as_str(),
                    branch_id,
                    &qualified_op,
                    args_hash,
                    effective_key,
                    self.inner.clock.now_timestamp(),
                    DEFAULT_MAX_APPROVAL_TTL_MS,
                    None,
                )
                .is_ok()
                {
                    authz_ctx.approved = true;
                    if proof.decided_by != ctx.principal.id {
                        authz_ctx.approver_is_different = true;
                    }
                }
            }

            let mut resource = ResourceAttributes::operation(
                &qualified_op,
                omni_tenant_id(),
                branch_id,
                branch_desc.trust,
                effective_side_effect,
            );
            resource.status = branch_desc.status;
            resource.classification =
                classification_for_operation(&qualified_op, field_name).to_owned();

            let exec_req = MutationExecutionRequest {
                tenant_scope: ctx.tenant_scope(),
                request_id: format!("{}:{field_name}", ctx.request_id),
                principal: ctx.principal.clone(),
                delegators: Vec::new(),
                resource,
                authz_context: authz_ctx,
                target_branch: branch_id.to_owned(),
                operation: qualified_op,
                arguments: args_json.clone(),
                side_effect: effective_side_effect,
                compensate_operation: compensate_op,
                connector_supports_idempotency: branch_desc.capabilities.idempotency,
                connector_supports_dry_run: branch_desc.capabilities.dry_run,
                dry_run,
                // Single-owner Omni Music rule: four_eyes = false!
                four_eyes: false,
                idempotency_key: idem_key,
                approval_proof: parsed_approval_proof.clone(),
                approval_claim: None,
                is_compensation: false,
                auto_approve_policies: Some(Arc::clone(&self.inner.auto_approve_policy)),
                remaining_cost_units: None,
                deadline_ms: 15_000,
                cancel: CancellationToken::new(),
            };

            match self
                .inner
                .mutation_pipeline
                .execute(exec_req, mutator.as_ref())
                .await
            {
                Ok(MutationExecutionResult::Applied {
                    result,
                    was_replayed,
                    ..
                }) => {
                    self.invalidate_response_cache_branch(&branch_desc.id);
                    last_replayed |= was_replayed;
                    let projected = if let Some(ExtendedType::Object(mut_obj)) =
                        ctx.snapshot.schema.types.get(mut_root.as_str())
                    {
                        if let Some(field_def) = mut_obj.fields.get(field_name) {
                            project_mutation_result(
                                &ctx.snapshot.schema,
                                &field_def.ty,
                                result,
                                Some(&field.selection_set),
                                Some(&validated.document),
                                Some(variables),
                            )
                        } else {
                            result
                        }
                    } else {
                        result
                    };
                    data_map.insert(resp_key.to_owned(), projected);
                }
                Ok(MutationExecutionResult::DryRun { dry_run_report, .. }) => {
                    data_map.insert(resp_key.to_owned(), dry_run_report);
                }
                Ok(MutationExecutionResult::ApprovalRequired { pending }) => {
                    let msg = format!(
                        "approval required for `{}` (taskId={}, approvalId={})",
                        pending.operation, pending.task_id, pending.approval_id
                    );
                    errors.push(GapError::new(ErrorCode::ApprovalRequired, msg));
                    let mut pending_val = serde_json::to_value(&pending).unwrap_or(JsonValue::Null);
                    if let JsonValue::Object(ref mut obj) = pending_val {
                        let mut redacted_args = args_json.clone();
                        redact_json_value_with_redactor(&self.inner.redactor, &mut redacted_args);
                        obj.insert("arguments".to_owned(), redacted_args);
                        obj.insert("alias".to_owned(), JsonValue::String(resp_key.to_owned()));
                    }
                    pending_approvals.push(pending_val);
                    data_map.insert(resp_key.to_owned(), JsonValue::Null);
                }
                Ok(MutationExecutionResult::ApprovalDeferred) => {
                    errors.push(GapError::new(
                        ErrorCode::ApprovalRequired,
                        "mutation requires human approval",
                    ));
                    data_map.insert(resp_key.to_owned(), JsonValue::Null);
                }
                Err(err) => {
                    errors.push(err);
                    data_map.insert(resp_key.to_owned(), JsonValue::Null);
                }
            }
        }

        let mut gap_ext = json!({
            "generation": generation,
            "partial": !errors.is_empty(),
            "wasReplayed": last_replayed,
        });
        if !pending_approvals.is_empty() {
            if let Some(obj) = gap_ext.as_object_mut() {
                obj.insert(
                    "pendingApprovals".to_owned(),
                    JsonValue::Array(pending_approvals),
                );
            }
        }

        let mut exts = JsonMap::new();
        exts.insert("gap".to_owned(), gap_ext);

        GraphqlResponse {
            data: Some(JsonValue::Object(data_map)),
            errors,
            extensions: exts,
        }
    }

    async fn exec_builtin_root(&self, call: BuiltinRootCall<'_>) -> GraphqlResponse {
        let BuiltinRootCall {
            ctx,
            caller_ctx,
            validated,
            variables,
            req_extensions,
            is_outer_registered,
            visibility,
            authz_ctx,
        } = call;
        let generation = ctx.snapshot.generation;
        let Some(op) = validated.operation() else {
            return error_graphql_response(
                generation,
                GapError::new(ErrorCode::ValidationError, "missing target operation"),
            );
        };

        let mut fields = Vec::new();
        let mut visiting = BTreeSet::new();
        if let Err(err) = collect_exec_fields(
            &validated.document,
            &op.selection_set.selections,
            &mut visiting,
            &mut fields,
        ) {
            return error_graphql_response(generation, err);
        }

        let mut root_data = JsonMap::new();
        let mut errors = Vec::new();
        let mut extra_gap_meta = JsonMap::new();

        for root_field in fields {
            let root_name = root_field.name.as_str();
            let resp_key = root_field.alias.as_ref().unwrap_or(&root_field.name).as_str();
            match root_name {
                "__metaGraph" => {
                    let svc = self.inner.discovery.load_full();
                    let mg = svc.meta_graph(ctx);
                    let raw = meta_graph_to_json(&mg);
                    let val = project_builtin_json(
                        &ctx.snapshot.schema,
                        "__MetaGraph",
                        raw,
                        &root_field.selection_set,
                        &validated.document,
                        variables,
                    );
                    root_data.insert(resp_key.to_owned(), val);
                }
                "__search" => match resolve_field_arguments_json(root_field, variables) {
                    Ok(args) => {
                        let req = SearchRequest {
                            query: args
                                .get("query")
                                .and_then(JsonValue::as_str)
                                .unwrap_or_default()
                                .to_owned(),
                            first: args
                                .get("first")
                                .and_then(JsonValue::as_u64)
                                .map_or(5, |n| usize::try_from(n).unwrap_or(5)),
                            kinds: Vec::new(),
                            branches: Vec::new(),
                            budget_tokens: args
                                .get("budgetTokens")
                                .and_then(JsonValue::as_u64)
                                .and_then(|n| u32::try_from(n).ok()),
                        };
                        let svc = self.inner.discovery.load_full();
                        match svc.search(ctx, req).await {
                            Ok(sr) => {
                                let raw = search_response_to_json(&sr);
                                let val = project_builtin_json(
                                    &ctx.snapshot.schema,
                                    "__SearchResult",
                                    raw,
                                    &root_field.selection_set,
                                    &validated.document,
                                    variables,
                                );
                                root_data.insert(resp_key.to_owned(), val);
                            }
                            Err(err) => {
                                errors.push(err);
                                root_data.insert(resp_key.to_owned(), JsonValue::Null);
                            }
                        }
                    }
                    Err(err) => {
                        errors.push(err);
                        root_data.insert(resp_key.to_owned(), JsonValue::Null);
                    }
                },
                "gap" => {
                    let mut sub_fields = Vec::new();
                    let mut sub_visit = BTreeSet::new();
                    if let Err(err) = collect_exec_fields(
                        &validated.document,
                        &root_field.selection_set.selections,
                        &mut sub_visit,
                        &mut sub_fields,
                    ) {
                        errors.push(err);
                        continue;
                    }
                    let mut gap_obj = JsonMap::new();
                    for sub in sub_fields {
                        let sub_name = sub.name.as_str();
                        let sub_key = sub.alias.as_ref().unwrap_or(&sub.name).as_str();
                        match (op.operation_type, sub_name) {
                            (OperationType::Query, "metaGraph") => {
                                let svc = self.inner.discovery.load_full();
                                let mg = svc.meta_graph(ctx);
                                let raw = meta_graph_to_json(&mg);
                                let val = project_builtin_json(
                                    &ctx.snapshot.schema,
                                    "MetaGraph",
                                    raw,
                                    &sub.selection_set,
                                    &validated.document,
                                    variables,
                                );
                                gap_obj.insert(sub_key.to_owned(), val);
                            }
                            (OperationType::Query, "resolve") => {
                                match self.exec_gap_resolve(ctx, sub, variables).await {
                                    Ok(raw) => {
                                        let val = project_builtin_json(
                                            &ctx.snapshot.schema,
                                            "Resolution",
                                            raw,
                                            &sub.selection_set,
                                            &validated.document,
                                            variables,
                                        );
                                        gap_obj.insert(sub_key.to_owned(), val);
                                    }
                                    Err(err) => {
                                        errors.push(err);
                                        gap_obj.insert(sub_key.to_owned(), JsonValue::Null);
                                    }
                                }
                            }
                            (OperationType::Query, "traverse") => {
                                match self.exec_gap_traverse(ctx, sub, variables, authz_ctx) {
                                    Ok(raw) => {
                                        let val = project_builtin_json(
                                            &ctx.snapshot.schema,
                                            "Subgraph",
                                            raw,
                                            &sub.selection_set,
                                            &validated.document,
                                            variables,
                                        );
                                        gap_obj.insert(sub_key.to_owned(), val);
                                    }
                                    Err(err) => {
                                        errors.push(err);
                                        gap_obj.insert(sub_key.to_owned(), JsonValue::Null);
                                    }
                                }
                            }
                            (OperationType::Query, "node") => {
                                match self.exec_gap_node(ctx, sub, variables, authz_ctx) {
                                    Ok(raw) => {
                                        let val = if raw.is_null() {
                                            JsonValue::Null
                                        } else {
                                            project_builtin_json(
                                                &ctx.snapshot.schema,
                                                "GapNode",
                                                raw,
                                                &sub.selection_set,
                                                &validated.document,
                                                variables,
                                            )
                                        };
                                        gap_obj.insert(sub_key.to_owned(), val);
                                    }
                                    Err(err) => {
                                        errors.push(err);
                                        gap_obj.insert(sub_key.to_owned(), JsonValue::Null);
                                    }
                                }
                            }
                            (OperationType::Query, "task") => {
                                match self.exec_gap_task(ctx, sub, variables, authz_ctx) {
                                    Ok(raw) => {
                                        let val = if raw.is_null() {
                                            JsonValue::Null
                                        } else {
                                            project_builtin_json(
                                                &ctx.snapshot.schema,
                                                "Task",
                                                raw,
                                                &sub.selection_set,
                                                &validated.document,
                                                variables,
                                            )
                                        };
                                        gap_obj.insert(sub_key.to_owned(), val);
                                    }
                                    Err(err) => {
                                        errors.push(err);
                                        gap_obj.insert(sub_key.to_owned(), JsonValue::Null);
                                    }
                                }
                            }
                            (OperationType::Query, "tasks") => {
                                match self.exec_gap_tasks(ctx, sub, variables, authz_ctx) {
                                    Ok(raw) => {
                                        let val = project_builtin_json(
                                            &ctx.snapshot.schema,
                                            "TaskConnection",
                                            raw,
                                            &sub.selection_set,
                                            &validated.document,
                                            variables,
                                        );
                                        gap_obj.insert(sub_key.to_owned(), val);
                                    }
                                    Err(err) => {
                                        errors.push(err);
                                        gap_obj.insert(sub_key.to_owned(), JsonValue::Null);
                                    }
                                }
                            }
                            (OperationType::Mutation, "submitTask") => {
                                match self.exec_gap_submit_task(ctx, sub, variables, authz_ctx) {
                                    Ok(raw) => {
                                        let val = project_builtin_json(
                                            &ctx.snapshot.schema,
                                            "Task",
                                            raw,
                                            &sub.selection_set,
                                            &validated.document,
                                            variables,
                                        );
                                        gap_obj.insert(sub_key.to_owned(), val);
                                    }
                                    Err(err) => {
                                        errors.push(err);
                                        gap_obj.insert(sub_key.to_owned(), JsonValue::Null);
                                    }
                                }
                            }
                            (OperationType::Mutation, "cancelTask") => {
                                match self.exec_gap_cancel_task(ctx, sub, variables, authz_ctx).await
                                {
                                    Ok(raw) => {
                                        let val = project_builtin_json(
                                            &ctx.snapshot.schema,
                                            "Task",
                                            raw,
                                            &sub.selection_set,
                                            &validated.document,
                                            variables,
                                        );
                                        gap_obj.insert(sub_key.to_owned(), val);
                                    }
                                    Err(err) => {
                                        errors.push(err);
                                        gap_obj.insert(sub_key.to_owned(), JsonValue::Null);
                                    }
                                }
                            }
                            (OperationType::Query, "decide") => {
                                match Box::pin(exec_gap_decide(self, ctx, sub, variables, authz_ctx))
                                    .await
                                {
                                    Ok(raw) => {
                                        let val = project_builtin_json(
                                            &ctx.snapshot.schema,
                                            "DecisionBatch",
                                            raw,
                                            &sub.selection_set,
                                            &validated.document,
                                            variables,
                                        );
                                        gap_obj.insert(sub_key.to_owned(), val);
                                    }
                                    Err(err) => {
                                        errors.push(err);
                                        gap_obj.insert(sub_key.to_owned(), JsonValue::Null);
                                    }
                                }
                            }
                            (OperationType::Query, "pipeline")
                            | (OperationType::Mutation, "runPipeline") => {
                                match exec_gap_pipeline(BuiltinPipelineRequest {
                                    engine: self,
                                    ctx,
                                    caller_ctx,
                                    validated,
                                    variables,
                                    req_extensions,
                                    is_outer_registered,
                                    visibility,
                                })
                                .await
                                {
                                    Ok(outcome) => {
                                        errors.extend(outcome.errors);
                                        if let Some(receipt_val) = outcome.receipt {
                                            extra_gap_meta
                                                .insert("receipt".to_owned(), receipt_val);
                                        }
                                        let val = project_builtin_json(
                                            &ctx.snapshot.schema,
                                            "PipelineResult",
                                            outcome.data,
                                            &sub.selection_set,
                                            &validated.document,
                                            variables,
                                        );
                                        gap_obj.insert(sub_key.to_owned(), val);
                                    }
                                    Err(err) => {
                                        errors.push(err);
                                        gap_obj.insert(sub_key.to_owned(), JsonValue::Null);
                                    }
                                }
                            }
                            (OperationType::Mutation, "decideApproval") => {
                                match self.exec_gap_decide_approval(ctx, sub, variables, authz_ctx) {
                                    Ok((raw, maybe_proof)) => {
                                        if let Some(proof) = maybe_proof {
                                            extra_gap_meta.insert(
                                                "approvalProof".to_owned(),
                                                approval_proof_to_json(&proof),
                                            );
                                        }
                                        let val = project_builtin_json(
                                            &ctx.snapshot.schema,
                                            "Task",
                                            raw,
                                            &sub.selection_set,
                                            &validated.document,
                                            variables,
                                        );
                                        gap_obj.insert(sub_key.to_owned(), val);
                                    }
                                    Err(err) => {
                                        errors.push(err);
                                        gap_obj.insert(sub_key.to_owned(), JsonValue::Null);
                                    }
                                }
                            }
                            _ => {
                                errors.push(GapError::new(
                                    ErrorCode::UnsupportedFeature,
                                    format!("unsupported GAP root field `gap.{sub_name}`"),
                                ));
                                gap_obj.insert(sub_key.to_owned(), JsonValue::Null);
                            }
                        }
                    }
                    root_data.insert(resp_key.to_owned(), JsonValue::Object(gap_obj));
                }
                other => {
                    errors.push(GapError::new(
                        ErrorCode::UnsupportedFeature,
                        format!("mixed/unsupported root field `{other}`"),
                    ));
                    root_data.insert(resp_key.to_owned(), JsonValue::Null);
                }
            }
        }

        extra_gap_meta.insert("generation".to_owned(), JsonValue::from(generation));
        extra_gap_meta.insert("partial".to_owned(), JsonValue::Bool(!errors.is_empty()));
        let mut exts = JsonMap::new();
        exts.insert("gap".to_owned(), JsonValue::Object(extra_gap_meta));

        GraphqlResponse {
            data: Some(JsonValue::Object(root_data)),
            errors,
            extensions: exts,
        }
    }

    async fn exec_gap_resolve(
        &self,
        ctx: &RequestContext,
        field: &Field,
        variables: &JsonMap<String, JsonValue>,
    ) -> GapResult<JsonValue> {
        let args = resolve_field_arguments_json(field, variables)?;
        let intent = args
            .get("intent")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| GapError::new(ErrorCode::ValidationError, "missing `intent`"))?;

        let mut constraints = ResolveConstraints::default();
        if let Some(c) = args.get("constraints").and_then(JsonValue::as_object) {
            if let Some(branches) = c.get("branches").and_then(JsonValue::as_array) {
                for b in branches {
                    if let Some(s) = b.as_str() {
                        constraints.branches.push(BranchId::new(s)?);
                    }
                }
            }
            if let Some(max_c) = c.get("maxCandidates").and_then(JsonValue::as_u64) {
                constraints.max_candidates = usize::try_from(max_c).unwrap_or(5).clamp(1, 10);
            }
            if let Some(budget) = c.get("budgetTokens").and_then(JsonValue::as_u64) {
                constraints.budget_tokens = u32::try_from(budget).ok();
            }
            if let Some(se) = c.get("maxSideEffect").and_then(JsonValue::as_str) {
                constraints.max_side_effect = match se {
                    "NONE" => SideEffectLevel::None,
                    "REVERSIBLE" => SideEffectLevel::Reversible,
                    "IRREVERSIBLE" => SideEffectLevel::Irreversible,
                    _ => SideEffectLevel::Unknown,
                };
            }
        }

        let svc = self.inner.discovery.load_full();
        let res = svc.resolve_detailed(ctx, constraints, intent).await?;
        let outcome_str = match res.outcome {
            DiscoveryOutcome::Resolved => "CONFIDENT",
            DiscoveryOutcome::Ambiguous => "AMBIGUOUS",
            DiscoveryOutcome::Abstained => "ABSTAINED",
            DiscoveryOutcome::Degraded => {
                if res.candidates.is_empty() {
                    "ABSTAINED"
                } else if res.candidates.len() == 1 {
                    "CONFIDENT"
                } else {
                    "AMBIGUOUS"
                }
            }
        };
        let abstention = res.abstention_reason.map(|r| match r {
            AbstentionReason::NoMatch => "NO_MATCH",
            AbstentionReason::LowConfidence => "LOW_CONFIDENCE",
            AbstentionReason::EmptyVisibleSet => "EMPTY_VISIBLE_SET",
        });
        let candidates: Vec<JsonValue> = res
            .candidates
            .into_iter()
            .map(|c| {
                let vars_val = serde_json::from_str::<JsonValue>(&c.variables_schema_json)
                    .unwrap_or_else(|_| json!({}));
                json!({
                    "groupId": c.group_id.as_str(),
                    "score": c.score,
                    "probability": c.probability,
                    "operation": {
                        "id": c.operation_id,
                        "branch": c.branch.as_str(),
                        "kind": c.kind,
                    },
                    "skeleton": c.skeleton,
                    "variablesSchema": vars_val,
                    "sdl": c.sdl,
                    "sideEffect": side_effect_str(c.side_effect),
                    "trust": trust_str(c.trust),
                    "why": c.why,
                })
            })
            .collect();

        Ok(json!({
            "outcome": outcome_str,
            "candidates": candidates,
            "abstentionReason": abstention,
            "calibrationId": res.calibration_id,
            "router": res.router,
            "tokensEstimate": res.tokens_estimate,
        }))
    }

    fn exec_gap_traverse(
        &self,
        ctx: &RequestContext,
        field: &Field,
        variables: &JsonMap<String, JsonValue>,
        authz_ctx: &AuthzContext,
    ) -> GapResult<JsonValue> {
        let mut res = ResourceAttributes::operation(
            "gap.traverse",
            omni_tenant_id(),
            "librarian",
            TrustTier::T0,
            SideEffectLevel::None,
        );
        res.status = gap_core::snapshot::BranchStatus::Active;
        if self
            .inner
            .policy
            .evaluate_single(&ctx.principal, AuthzAction::Traverse, &res, authz_ctx)
            .decision
            != DecisionKind::Allow
        {
            return Err(GapError::new(ErrorCode::Forbidden, "access denied"));
        }

        let arg_map = ast_args_to_arg_values(field)?;
        let sel_fields = ast_selection_to_plan_fields(&field.selection_set.selections);
        let vars_btree: BTreeMap<String, JsonValue> =
            variables.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let plan = validate_and_plan_traverse(
            ctx.tenant.as_str(),
            &arg_map,
            &sel_fields,
            &vars_btree,
            TraversePlanLimits::default(),
        )?;

        let tenant = ctx.tenant_scope();
        let caller = store_caller_from_principal(&ctx.principal);
        let binding = CursorBinding {
            tenant: ctx.tenant.clone(),
            op_hash: "gap.traverse".to_owned(),
            generation_family: "omni-music".to_owned(),
            generation: ctx.snapshot.generation,
            schema_hash: format!("v{}", ctx.snapshot.policy_version),
        };
        let corr_id = ctx.request_id.to_string();
        let exec_ctx = TraverseExecContext {
            cursor_key: &self.inner.cursor_key,
            binding: &binding,
            now: self.inner.clock.now_timestamp(),
            correlation_id: &corr_id,
        };
        let result = execute_traverse(
            &*self.inner.stores.context,
            &tenant,
            &caller,
            &plan,
            &exec_ctx,
        )?;
        serde_json::to_value(&result.subgraph).map_err(|e| {
            GapError::new(ErrorCode::Internal, format!("serialize subgraph failed: {e}"))
        })
    }

    fn exec_gap_node(
        &self,
        ctx: &RequestContext,
        field: &Field,
        variables: &JsonMap<String, JsonValue>,
        authz_ctx: &AuthzContext,
    ) -> GapResult<JsonValue> {
        let res = ResourceAttributes::operation(
            "gap.node",
            omni_tenant_id(),
            "librarian",
            TrustTier::T0,
            SideEffectLevel::None,
        );
        if self
            .inner
            .policy
            .evaluate_single(&ctx.principal, AuthzAction::Traverse, &res, authz_ctx)
            .decision
            != DecisionKind::Allow
        {
            return Err(GapError::new(ErrorCode::Forbidden, "access denied"));
        }

        let arg_map = ast_args_to_arg_values(field)?;
        let vars_btree: BTreeMap<String, JsonValue> =
            variables.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let plan = validate_and_plan_node_lookup(&arg_map, &vars_btree)?;
        let tenant = ctx.tenant_scope();
        let caller = store_caller_from_principal(&ctx.principal);
        let corr_id = ctx.request_id.to_string();
        let maybe_node = execute_node_lookup(
            &*self.inner.stores.context,
            &tenant,
            &caller,
            &plan,
            &corr_id,
        )?;
        match maybe_node {
            Some(node) => serde_json::to_value(&node).map_err(|e| {
                GapError::new(ErrorCode::Internal, format!("serialize node failed: {e}"))
            }),
            None => Ok(JsonValue::Null),
        }
    }

    fn last_task_seq(&self, tenant: &TenantScope, task_id: TaskId) -> Option<u64> {
        self.inner
            .stores
            .tasks
            .events_from(tenant, task_id, 1)
            .ok()
            .and_then(|evts| evts.last().map(|e| e.seq))
    }

    fn exec_gap_task(
        &self,
        ctx: &RequestContext,
        field: &Field,
        variables: &JsonMap<String, JsonValue>,
        authz_ctx: &AuthzContext,
    ) -> GapResult<JsonValue> {
        let res = ResourceAttributes::operation(
            "gap.task",
            omni_tenant_id(),
            "librarian",
            TrustTier::T0,
            SideEffectLevel::None,
        );
        if self
            .inner
            .policy
            .evaluate_single(&ctx.principal, AuthzAction::Execute, &res, authz_ctx)
            .decision
            != DecisionKind::Allow
        {
            return Err(GapError::new(ErrorCode::Forbidden, "access denied"));
        }

        let args = resolve_field_arguments_json(field, variables)?;
        let id_str = args
            .get("id")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| GapError::new(ErrorCode::ValidationError, "missing task `id`"))?;
        let task_id = id_str.parse::<TaskId>().map_err(|_| {
            GapError::new(
                ErrorCode::ValidationError,
                format!("invalid task id `{id_str}`"),
            )
        })?;
        let te = self.task_engine()?;
        match te.gap_task(ctx, task_id) {
            Ok(Some(view)) => Ok(task_view_to_json(&view)),
            Ok(None) => Ok(JsonValue::Null),
            Err(_) => {
                let tenant = ctx.tenant_scope();
                match self
                    .inner
                    .stores
                    .tasks
                    .get_task(&tenant, task_id)
                    .map_err(|e| e.into_gap_error("get-task-fallback"))?
                {
                    Some(rec) => {
                        let last_seq = self.last_task_seq(&tenant, task_id);
                        task_record_or_approval_to_json(&rec, None, last_seq)
                    }
                    None => Ok(JsonValue::Null),
                }
            }
        }
    }

    fn exec_gap_tasks(
        &self,
        ctx: &RequestContext,
        field: &Field,
        variables: &JsonMap<String, JsonValue>,
        authz_ctx: &AuthzContext,
    ) -> GapResult<JsonValue> {
        let res = ResourceAttributes::operation(
            "gap.tasks",
            omni_tenant_id(),
            "librarian",
            TrustTier::T0,
            SideEffectLevel::None,
        );
        if self
            .inner
            .policy
            .evaluate_single(&ctx.principal, AuthzAction::Execute, &res, authz_ctx)
            .decision
            != DecisionKind::Allow
        {
            return Err(GapError::new(ErrorCode::Forbidden, "access denied"));
        }

        let args = resolve_field_arguments_json(field, variables)?;
        let mut filter = TaskListFilter::default();
        if let Some(first) = args.get("first").and_then(JsonValue::as_u64) {
            filter.first = usize::try_from(first).ok();
        }
        if let Some(after) = args.get("after").and_then(JsonValue::as_str) {
            filter.after = Some(after.to_owned());
        }
        if let Some(f) = args.get("filter").and_then(JsonValue::as_object) {
            if let Some(ctx_id) = f.get("contextId").and_then(JsonValue::as_str) {
                filter.context_id = Some(ctx_id.to_owned());
            }
            if let Some(states) = f.get("state").and_then(JsonValue::as_array) {
                let mut parsed = Vec::new();
                for st in states {
                    if let Some(s) = st.as_str() {
                        if let Some(ts) = parse_task_status_graphql(s) {
                            parsed.push(ts);
                        }
                    }
                }
                filter.states = Some(parsed);
            }
        }

        let after_id = match filter.after.as_deref() {
            Some(cur) if !cur.trim().is_empty() => Some(cur.parse::<TaskId>().map_err(|_| {
                GapError::new(
                    ErrorCode::ValidationError,
                    format!("invalid task pagination cursor `{cur}`"),
                )
            })?),
            _ => None,
        };
        let page_size = filter.first.unwrap_or(20).clamp(1, 200);
        let tenant = ctx.tenant_scope();
        let all = self
            .inner
            .stores
            .tasks
            .list_tasks(
                &tenant,
                &TaskQueryFilter {
                    status: None,
                    limit: None,
                },
            )
            .map_err(|e| e.into_gap_error("list-tasks"))?;

        let mut filtered: Vec<(TaskId, JsonValue)> = Vec::new();
        for rec in &all {
            if is_non_gap_task_payload(&rec.payload_json) {
                continue;
            }
            if let Some(after) = after_id {
                if rec.task_id <= after {
                    continue;
                }
            }
            if let Some(ref states) = filter.states {
                if !states.contains(&rec.status) {
                    continue;
                }
            }
            if let Ok(view) = gap_exec::tasks::TaskView::from_record(rec) {
                if let Some(ref ctx_id) = filter.context_id {
                    if view.context_id.as_deref() != Some(ctx_id.as_str()) {
                        continue;
                    }
                }
                filtered.push((rec.task_id, task_view_to_json(&view)));
            } else {
                if filter.context_id.is_some() {
                    continue;
                }
                let last_seq = self.last_task_seq(&tenant, rec.task_id);
                let val = task_record_or_approval_to_json(rec, None, last_seq)?;
                filtered.push((rec.task_id, val));
            }
        }

        let has_next_page = filtered.len() > page_size;
        if has_next_page {
            filtered.truncate(page_size);
        }
        let end_cursor = filtered.last().map(|(id, _)| id.to_string());
        let nodes: Vec<JsonValue> = filtered.into_iter().map(|(_, v)| v).collect();
        Ok(json!({
            "nodes": nodes,
            "pageInfo": {
                "hasNextPage": has_next_page,
                "endCursor": end_cursor,
            }
        }))
    }

    fn exec_gap_submit_task(
        &self,
        ctx: &RequestContext,
        field: &Field,
        variables: &JsonMap<String, JsonValue>,
        authz_ctx: &AuthzContext,
    ) -> GapResult<JsonValue> {
        let res = ResourceAttributes::operation(
            "gap.submitTask",
            omni_tenant_id(),
            "librarian",
            TrustTier::T0,
            SideEffectLevel::Reversible,
        );
        if self
            .inner
            .policy
            .evaluate_single(&ctx.principal, AuthzAction::SubmitTask, &res, authz_ctx)
            .decision
            != DecisionKind::Allow
        {
            return Err(GapError::new(ErrorCode::Forbidden, "access denied"));
        }

        let args = resolve_field_arguments_json(field, variables)?;
        let input_obj = args
            .get("input")
            .and_then(JsonValue::as_object)
            .ok_or_else(|| GapError::new(ErrorCode::ValidationError, "missing `input`"))?;
        let input = parse_submit_task_input(input_obj)?;
        let te = self.task_engine()?;
        let view = te.gap_submit_task(ctx, input)?;
        Ok(task_view_to_json(&view))
    }

    async fn exec_gap_cancel_task(
        &self,
        ctx: &RequestContext,
        field: &Field,
        variables: &JsonMap<String, JsonValue>,
        authz_ctx: &AuthzContext,
    ) -> GapResult<JsonValue> {
        let res = ResourceAttributes::operation(
            "gap.cancelTask",
            omni_tenant_id(),
            "librarian",
            TrustTier::T0,
            SideEffectLevel::Reversible,
        );
        if self
            .inner
            .policy
            .evaluate_single(&ctx.principal, AuthzAction::CancelTask, &res, authz_ctx)
            .decision
            != DecisionKind::Allow
        {
            return Err(GapError::new(ErrorCode::Forbidden, "access denied"));
        }

        let args = resolve_field_arguments_json(field, variables)?;
        let id_str = args
            .get("id")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| GapError::new(ErrorCode::ValidationError, "missing task `id`"))?;
        let task_id = id_str.parse::<TaskId>().map_err(|_| {
            GapError::new(
                ErrorCode::ValidationError,
                format!("invalid task id `{id_str}`"),
            )
        })?;
        let reason = args.get("reason").and_then(JsonValue::as_str);
        let tenant = ctx.tenant_scope();
        if let Some(rec) = self
            .inner
            .stores
            .tasks
            .get_task(&tenant, task_id)
            .map_err(|e| e.into_gap_error("get-task-before-cancel"))?
        {
            if gap_exec::tasks::TaskView::from_record(&rec).is_err() {
                if rec.status == TaskStatus::Canceled {
                    let last_seq = self.last_task_seq(&tenant, task_id);
                    return task_record_or_approval_to_json(&rec, None, last_seq);
                }
                if rec.status.is_terminal() {
                    return Err(GapError::new(
                        ErrorCode::TaskInvalidState,
                        format!(
                            "cannot cancel task `{task_id}` in terminal state {:?}",
                            rec.status
                        ),
                    ));
                }
                let (updated, evt) = self
                    .inner
                    .stores
                    .tasks
                    .transition_task(
                        &tenant,
                        &TaskTransitionRequest {
                            task_id,
                            to_status: TaskStatus::Canceled,
                            payload_json: None,
                            lease_owner: Some(None),
                            lease_expires_at: Some(None),
                            event_payload_json: json!({ "reason": reason }).to_string(),
                            now: self.inner.clock.now_timestamp(),
                        },
                    )
                    .map_err(|e| e.into_gap_error("cancel-approval-task"))?;
                return task_record_or_approval_to_json(&updated, reason, Some(evt.seq));
            }
        }
        if let Ok(guard) = self.inner.media_cancel_hook.read() {
            if let Some(ref hook) = *guard {
                hook(id_str);
            }
        }
        let te = self.task_engine()?;
        let view = te.gap_cancel_task(ctx, task_id, reason).await?;
        Ok(task_view_to_json(&view))
    }

    fn exec_gap_decide_approval(
        &self,
        ctx: &RequestContext,
        field: &Field,
        variables: &JsonMap<String, JsonValue>,
        authz_ctx: &AuthzContext,
    ) -> GapResult<(JsonValue, Option<ApprovalProof>)> {
        let res = ResourceAttributes::operation(
            "gap.decideApproval",
            omni_tenant_id(),
            "system",
            TrustTier::T0,
            SideEffectLevel::Irreversible,
        );
        if self
            .inner
            .policy
            .evaluate_single(&ctx.principal, AuthzAction::DecideApproval, &res, authz_ctx)
            .decision
            != DecisionKind::Allow
        {
            return Err(GapError::new(ErrorCode::Forbidden, "access denied"));
        }

        let args = resolve_field_arguments_json(field, variables)?;
        let task_id_str = args
            .get("taskId")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| GapError::new(ErrorCode::ValidationError, "missing `taskId`"))?;
        let task_id = task_id_str.parse::<TaskId>().map_err(|_| {
            GapError::new(
                ErrorCode::ValidationError,
                format!("invalid taskId `{task_id_str}`"),
            )
        })?;
        let approval_id = args
            .get("approvalId")
            .and_then(JsonValue::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| GapError::new(ErrorCode::ValidationError, "missing `approvalId`"))?;
        let decision = args
            .get("decision")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| GapError::new(ErrorCode::ValidationError, "missing `decision`"))?;
        let approve = match decision {
            "APPROVE" => true,
            "DENY" => false,
            other => {
                return Err(GapError::new(
                    ErrorCode::ValidationError,
                    format!("invalid ApprovalDecision `{other}`"),
                ));
            }
        };
        let note = args.get("note").and_then(JsonValue::as_str);

        let tenant = ctx.tenant_scope();
        if let Some(rec) = self
            .inner
            .stores
            .tasks
            .get_task(&tenant, task_id)
            .map_err(|e| e.into_gap_error("get-approval-task"))?
        {
            if let Ok(pending) = serde_json::from_str::<PendingApproval>(&rec.payload_json) {
                if pending.approval_id.to_string() != approval_id {
                    return Err(GapError::new(
                        ErrorCode::ValidationError,
                        format!(
                            "approvalId `{approval_id}` does not match pending approval `{}` for task `{task_id}`",
                            pending.approval_id
                        ),
                    ));
                }
            }
        }

        match self.inner.approval_gate.decide_approval(
            &tenant,
            task_id,
            &ctx.principal.id,
            approve,
            note,
        )? {
            ApprovalDecisionOutcome::Approved { task, proof } => {
                let _ = crate::agent::clear_pending_gap_approval(&task_id.to_string());
                let last_seq = self.last_task_seq(&tenant, task.task_id);
                Ok((
                    task_record_or_approval_to_json(&task, None, last_seq)?,
                    Some(proof),
                ))
            }
            ApprovalDecisionOutcome::Rejected { task, reason } => {
                let _ = crate::agent::clear_pending_gap_approval(&task_id.to_string());
                let last_seq = self.last_task_seq(&tenant, task.task_id);
                Ok((
                    task_record_or_approval_to_json(&task, Some(&reason), last_seq)?,
                    None,
                ))
            }
        }
    }
}

struct BranchJoinFetcher {
    registry: Arc<ConnectorRegistry>,
    branch_uid: BranchUid,
    tenant_id: String,
    request_id: String,
    generation: u64,
    hop_count: u32,
    trace_path: Vec<String>,
    target_operation: String,
    rhs_key_fields: Vec<String>,
    selection: Vec<SelectionField>,
    schema: Arc<Schema>,
    rhs_elem_type: Option<Type>,
    timeout: Duration,
}

impl ForeachBatchFetcher for BranchJoinFetcher {
    fn fetch_batch(
        &self,
        keys: Vec<Vec<JsonValue>>,
    ) -> Pin<Box<dyn std::future::Future<Output = GapResult<ForeachChunkOutput>> + Send + '_>> {
        Box::pin(async move {
            let foreach_sets: Vec<VariableSet> = keys
                .into_iter()
                .enumerate()
                .map(|(idx, tuple)| {
                    let mut map = JsonMap::new();
                    for (field_name, val) in self.rhs_key_fields.iter().zip(tuple) {
                        map.insert(field_name.clone(), val);
                    }
                    VariableSet {
                        index: u32::try_from(idx).unwrap_or(u32::MAX),
                        values: Some(json_map_to_prost_struct(&map)),
                    }
                })
                .collect();

            let deadline = TokioInstant::now() + self.timeout;
            let req = QueryRequest {
                ctx: Some(CallContext {
                    tenant_id: self.tenant_id.clone(),
                    request_id: self.request_id.clone(),
                    traceparent: String::new(),
                    deadline_unix_ms: 0,
                    remaining_cost_units: 1000,
                    principal: None,
                    hop_count: self.hop_count,
                    trace_path: self.trace_path.clone(),
                    idempotency_key: String::new(),
                    snapshot_generation: self.generation,
                }),
                operation: self.target_operation.clone(),
                arguments: Some(json_map_to_prost_struct(&JsonMap::new())),
                selection: (!self.selection.is_empty()).then(|| ProtoSelection {
                    fields: to_proto_selection(&self.selection),
                }),
                predicate: None,
                order_by: Vec::new(),
                page: None,
                foreach: foreach_sets,
                as_of: String::new(),
            };

            let mut scope_meta = BTreeMap::new();
            if self.hop_count > 0 {
                scope_meta.insert(
                    gap_a2a::SCOPE_HOP_HEADER.to_owned(),
                    self.hop_count.to_string(),
                );
            }
            if !self.trace_path.is_empty() {
                scope_meta.insert(
                    gap_a2a::SCOPE_TRACE_PATH_HEADER.to_owned(),
                    self.trace_path.join(","),
                );
            }
            let scope = CallScope {
                cancel: CancellationToken::new(),
                deadline,
                request_id: self.request_id.clone(),
                tenant_id: self.tenant_id.clone(),
                traceparent: String::new(),
                metadata: scope_meta,
            };

            let registered = self.registry.get(&self.branch_uid).ok_or_else(|| {
                GapError::new(
                    ErrorCode::BranchError,
                    format!("join branch `{}` not registered", self.branch_uid),
                )
            })?;

            let mut stream = registered
                .client()
                .query(req, scope)
                .await
                .map_err(|err| GapError::new(ErrorCode::BranchError, err.message()))?;

            let mut rows = Vec::new();
            while let Some(item) = stream.next().await {
                let msg =
                    item.map_err(|err| GapError::new(ErrorCode::BranchError, err.message()))?;
                match msg.chunk {
                    Some(query_response::Chunk::Rows(chunk)) => {
                        if let Some(err) = chunk.error {
                            return Err(GapError::new(ErrorCode::BranchError, err.message));
                        }
                        for row_struct in chunk.rows {
                            let raw_row = JsonValue::Object(prost_struct_to_json_map(&row_struct));
                            let coerced_row = match &self.rhs_elem_type {
                                Some(ty) => {
                                    coerce_value_to_graphql_type(&self.schema, ty, raw_row)
                                }
                                None => raw_row,
                            };
                            rows.push(coerced_row);
                        }
                    }
                    Some(query_response::Chunk::Complete(_)) | None => {}
                }
            }

            Ok(ForeachChunkOutput::flat(
                rows,
                self.rhs_key_fields.clone(),
                None,
            ))
        })
    }
}

fn to_proto_selection(fields: &[SelectionField]) -> Vec<ProtoSelectionField> {
    fields
        .iter()
        .map(|f| ProtoSelectionField {
            name: f.name.clone(),
            alias: f.alias.clone().unwrap_or_default(),
            args: None,
            children: (!f.children.is_empty()).then(|| ProtoSelection {
                fields: to_proto_selection(&f.children),
            }),
        })
        .collect()
}

pub(super) struct ExtractedJoinSpec {
    pub(super) root_response_key: String,
    pub(super) lhs_path: Vec<String>,
    pub(super) field_response_key: String,
    pub(super) edge: JoinEdge,
    pub(super) rhs_selection: Vec<SelectionField>,
    pub(super) rhs_elem_type: Option<Type>,
    pub(super) injected_helper_keys: Vec<String>,
}

fn is_root_null_denied(
    authz_report: &gap_sec::authz::PlanAuthzReport,
    root_response_key: &str,
) -> bool {
    authz_report.field_decisions.iter().any(|d| {
        d.path == root_response_key
            && matches!(
                d.outcome,
                FieldDecisionOutcome::NullWithError | FieldDecisionOutcome::FailWhole
            )
    })
}

fn process_split_plan_node(
    node: &mut PlanNode,
    snapshot: &Snapshot,
    authz_report: &gap_sec::authz::PlanAuthzReport,
    variables: &JsonMap<String, JsonValue>,
    out_specs: &mut Vec<ExtractedJoinSpec>,
    denied_null_roots: &mut Vec<String>,
) -> bool {
    match node {
        PlanNode::Fetch(fetch) => {
            if is_root_null_denied(authz_report, &fetch.response_key) {
                denied_null_roots.push(fetch.response_key.clone());
                return false;
            }
            extract_joins_from_fetch(fetch, snapshot, authz_report, variables, out_specs);
            true
        }
        PlanNode::Parallel { nodes } | PlanNode::Sequence { nodes } => {
            let mut kept = Vec::with_capacity(nodes.len());
            for mut child in std::mem::take(nodes) {
                if process_split_plan_node(
                    &mut child,
                    snapshot,
                    authz_report,
                    variables,
                    out_specs,
                    denied_null_roots,
                ) {
                    kept.push(child);
                }
            }
            *nodes = kept;
            !nodes.is_empty()
        }
        _ => true,
    }
}

fn collect_fetch_ops(node: &PlanNode, out: &mut Vec<(String, String)>) {
    match node {
        PlanNode::Fetch(fetch) => {
            out.push((fetch.response_key.clone(), fetch.operation.clone()));
        }
        PlanNode::Parallel { nodes } | PlanNode::Sequence { nodes } => {
            for child in nodes {
                collect_fetch_ops(child, out);
            }
        }
        PlanNode::Flatten { child, .. } => collect_fetch_ops(child, out),
        PlanNode::Gate(g) => collect_fetch_ops(&g.child, out),
        _ => {}
    }
}

pub(super) fn split_joins_from_plan(
    plan: &Plan,
    snapshot: &Snapshot,
    authz_report: &gap_sec::authz::PlanAuthzReport,
    variables: &JsonMap<String, JsonValue>,
) -> (Plan, Vec<ExtractedJoinSpec>, Vec<String>) {
    let mut new_plan = plan.clone();
    let mut specs = Vec::new();
    let mut denied_null_roots = Vec::new();

    if !process_split_plan_node(
        &mut new_plan.root,
        snapshot,
        authz_report,
        variables,
        &mut specs,
        &mut denied_null_roots,
    ) {
        new_plan.root = PlanNode::Parallel { nodes: Vec::new() };
    }

    (new_plan, specs, denied_null_roots)
}

fn selection_field_included(
    directives: &[SelectionDirective],
    variables: &JsonMap<String, JsonValue>,
) -> bool {
    for dir in directives {
        let cond = match &dir.if_arg {
            ArgValue::Literal(v) => v.as_bool(),
            ArgValue::Variable(name) => variables.get(name).and_then(JsonValue::as_bool),
            _ => None,
        };
        match dir.name.as_str() {
            "include" if !cond.unwrap_or(true) => return false,
            "skip" if cond.unwrap_or(false) => return false,
            _ => {}
        }
    }
    true
}

fn join_field_type_on_schema<'a>(
    schema: &'a Schema,
    type_name: &str,
    field_name: &str,
) -> Option<&'a Type> {
    match schema.types.get(type_name)? {
        ExtendedType::Object(obj) => obj.fields.get(field_name).map(|f| &f.ty),
        ExtendedType::Interface(iface) => iface.fields.get(field_name).map(|f| &f.ty),
        _ => None,
    }
}

fn merge_join_json_values(dst: &mut JsonValue, src: JsonValue) {
    match (dst, src) {
        (JsonValue::Object(d_map), JsonValue::Object(s_map)) => {
            for (k, v) in s_map {
                if let Some(existing) = d_map.get_mut(&k) {
                    merge_join_json_values(existing, v);
                } else {
                    d_map.insert(k, v);
                }
            }
        }
        (JsonValue::Array(d_arr), JsonValue::Array(s_arr)) if d_arr.len() == s_arr.len() => {
            for (d_item, s_item) in d_arr.iter_mut().zip(s_arr) {
                merge_join_json_values(d_item, s_item);
            }
        }
        (dst_slot, src_val) => {
            *dst_slot = src_val;
        }
    }
}

fn project_join_selection_value(
    schema: &Schema,
    ty: Option<&Type>,
    value: JsonValue,
    selection: &[SelectionField],
    variables: &JsonMap<String, JsonValue>,
) -> JsonValue {
    if selection.is_empty() {
        return value;
    }
    match value {
        JsonValue::Null => JsonValue::Null,
        JsonValue::Array(items) => JsonValue::Array(
            items
                .into_iter()
                .map(|item| project_join_selection_value(schema, ty, item, selection, variables))
                .collect(),
        ),
        JsonValue::Object(obj_map) => {
            let concrete_type = ty.map(|t| unwrap_schema_named_type(t).as_str());
            let runtime_type = obj_map
                .get("__typename")
                .and_then(JsonValue::as_str)
                .or(concrete_type);
            let mut out = JsonMap::new();
            for sel in selection {
                if !selection_field_included(&sel.directives, variables) {
                    continue;
                }
                let resp_key = sel.response_key();
                if sel.name == "__typename" {
                    if let Some(rt) = runtime_type {
                        out.insert(resp_key.to_owned(), JsonValue::String(rt.to_owned()));
                    }
                    continue;
                }
                let raw_child = obj_map.get(&sel.name).cloned().unwrap_or(JsonValue::Null);
                let child_ty = runtime_type
                    .and_then(|rt| join_field_type_on_schema(schema, rt, &sel.name))
                    .or_else(|| {
                        concrete_type.and_then(|ct| join_field_type_on_schema(schema, ct, &sel.name))
                    });
                let projected_child = if !sel.children.is_empty() {
                    project_join_selection_value(
                        schema,
                        child_ty,
                        raw_child,
                        &sel.children,
                        variables,
                    )
                } else if let Some(cty) = child_ty {
                    coerce_value_to_graphql_type(schema, cty, raw_child)
                } else {
                    raw_child
                };
                if let Some(existing) = out.get_mut(resp_key) {
                    merge_join_json_values(existing, projected_child);
                } else {
                    out.insert(resp_key.to_owned(), projected_child);
                }
            }
            JsonValue::Object(out)
        }
        other => other,
    }
}

fn collect_lhs_at_path(val: &JsonValue, path: &[String], out: &mut Vec<JsonValue>) {
    if val.is_null() {
        return;
    }
    if path.is_empty() {
        if val.is_object() {
            out.push(val.clone());
        } else if let Some(arr) = val.as_array() {
            for elem in arr {
                if !elem.is_null() {
                    out.push(elem.clone());
                }
            }
        }
        return;
    }
    let (head, tail) = (&path[0], &path[1..]);
    if let Some(obj) = val.as_object() {
        if let Some(child) = obj.get(head) {
            collect_lhs_at_path(child, tail, out);
        }
    } else if let Some(arr) = val.as_array() {
        for elem in arr {
            collect_lhs_at_path(elem, path, out);
        }
    }
}

fn write_lhs_at_path(
    val: &mut JsonValue,
    path: &[String],
    stitched: &mut std::collections::VecDeque<JsonValue>,
) {
    if val.is_null() {
        return;
    }
    if path.is_empty() {
        if val.is_object() {
            if let Some(next) = stitched.pop_front() {
                *val = next;
            }
        } else if let Some(arr) = val.as_array_mut() {
            for elem in arr.iter_mut() {
                if !elem.is_null() {
                    if let Some(next) = stitched.pop_front() {
                        *elem = next;
                    }
                }
            }
        }
        return;
    }
    let (head, tail) = (&path[0], &path[1..]);
    if let Some(obj) = val.as_object_mut() {
        if let Some(child) = obj.get_mut(head) {
            write_lhs_at_path(child, tail, stitched);
        }
    } else if let Some(arr) = val.as_array_mut() {
        for elem in arr.iter_mut() {
            write_lhs_at_path(elem, path, stitched);
        }
    }
}

fn extract_joins_from_fetch(
    fetch: &mut Fetch,
    snapshot: &Snapshot,
    authz_report: &gap_sec::authz::PlanAuthzReport,
    variables: &JsonMap<String, JsonValue>,
    out_specs: &mut Vec<ExtractedJoinSpec>,
) {
    let Some(root_obj) = snapshot
        .schema
        .root_operation(OperationType::Query)
        .and_then(|root_name| match snapshot.schema.types.get(root_name.as_str()) {
            Some(ExtendedType::Object(obj)) => Some(obj),
            _ => None,
        })
    else {
        return;
    };

    let Some(root_field_def) = root_obj.fields.get(fetch.operation.as_str()) else {
        return;
    };
    let lhs_type_name = unwrap_schema_named_type(&root_field_def.ty)
        .as_str()
        .to_owned();

    extract_joins_recursive(
        &mut fetch.selection,
        &lhs_type_name,
        &[],
        &fetch.response_key,
        root_obj,
        snapshot,
        authz_report,
        variables,
        out_specs,
    );
}

#[allow(clippy::too_many_arguments)]
fn extract_joins_recursive(
    selection: &mut Vec<SelectionField>,
    lhs_type_name: &str,
    prefix_path: &[String],
    root_response_key: &str,
    root_obj: &apollo_compiler::schema::ObjectType,
    snapshot: &Snapshot,
    authz_report: &gap_sec::authz::PlanAuthzReport,
    variables: &JsonMap<String, JsonValue>,
    out_specs: &mut Vec<ExtractedJoinSpec>,
) {
    let lhs_obj = match snapshot.schema.types.get(lhs_type_name) {
        Some(ExtendedType::Object(obj)) => Some(obj),
        _ => None,
    };

    let mut retained: Vec<SelectionField> = Vec::with_capacity(selection.len());

    for mut sel in std::mem::take(selection) {
        if let Some(edge) = snapshot.joins.lookup(lhs_type_name, &sel.name) {
            if !selection_field_included(&sel.directives, variables) {
                continue;
            }
            let field_resp_key = sel.response_key().to_owned();
            let full_path = if prefix_path.is_empty() {
                format!("{root_response_key}.{field_resp_key}")
            } else {
                format!(
                    "{root_response_key}.{}.{field_resp_key}",
                    prefix_path.join(".")
                )
            };
            let denied = authz_report.field_decisions.iter().any(|d| {
                d.path == full_path
                    && matches!(
                        d.outcome,
                        FieldDecisionOutcome::NullWithError | FieldDecisionOutcome::FailWhole
                    )
            });

            if !denied {
                let mut added_names = Vec::new();
                for k in &edge.keys {
                    let already_selected = retained
                        .iter()
                        .any(|s| s.name == k.source_field && s.alias.is_none());
                    if !already_selected {
                        added_names.push(k.source_field.clone());
                    }
                }
                for helper in &added_names {
                    if !retained.iter().any(|r| r.name == *helper) {
                        retained.push(SelectionField::leaf(helper.clone()));
                    }
                }
                let rhs_elem_type = root_obj
                    .fields
                    .get(edge.target_operation.name())
                    .map(|fdef| Type::Named(unwrap_schema_named_type(&fdef.ty).clone()));
                out_specs.push(ExtractedJoinSpec {
                    root_response_key: root_response_key.to_owned(),
                    lhs_path: prefix_path.to_vec(),
                    field_response_key: field_resp_key,
                    edge: edge.clone(),
                    rhs_selection: sel.children,
                    rhs_elem_type,
                    injected_helper_keys: added_names,
                });
            }
        } else {
            if !sel.children.is_empty() {
                if let Some(pobj) = lhs_obj {
                    if let Some(fdef) = pobj.fields.get(sel.name.as_str()) {
                        let child_ty = unwrap_schema_named_type(&fdef.ty).as_str().to_owned();
                        let mut next_prefix = prefix_path.to_vec();
                        next_prefix.push(sel.response_key().to_owned());
                        extract_joins_recursive(
                            &mut sel.children,
                            &child_ty,
                            &next_prefix,
                            root_response_key,
                            root_obj,
                            snapshot,
                            authz_report,
                            variables,
                            out_specs,
                        );
                    }
                }
            }
            retained.push(sel);
        }
    }

    *selection = retained;
}

fn inject_join_fields_into_schema(
    schema: &mut Schema,
    snapshot: &Snapshot,
    joins: &JoinGraph,
) -> GapResult<()> {
    for edge in joins.active_edges() {
        let target_op_name = edge.target_operation.name();
        let target_field_ty = snapshot
            .schema
            .root_operation(OperationType::Query)
            .and_then(|qn| match schema.types.get(qn.as_str()) {
                Some(ExtendedType::Object(obj)) => {
                    obj.fields.get(target_op_name).map(|f| f.ty.clone())
                }
                _ => None,
            })
            .ok_or_else(|| {
                GapError::new(
                    ErrorCode::ValidationError,
                    format!(
                        "join `{}` target operation `{}` not found on Query",
                        edge.id, edge.target_operation
                    ),
                )
            })?;

        let named_rhs = unwrap_schema_named_type(&target_field_ty).clone();
        let join_ty = match edge.cardinality {
            gap_core::joingraph::JoinCardinality::OneToOne
            | gap_core::joingraph::JoinCardinality::ManyToOne => Type::Named(named_rhs),
            gap_core::joingraph::JoinCardinality::OneToMany
            | gap_core::joingraph::JoinCardinality::ManyToMany => {
                Type::List(Box::new(Type::Named(named_rhs)))
            }
        };

        let Some(ExtendedType::Object(src_obj)) = schema.types.get_mut(edge.source_type.as_str())
        else {
            return Err(GapError::new(
                ErrorCode::ValidationError,
                format!(
                    "join `{}` source type `{}` not found in composed schema",
                    edge.id, edge.source_type
                ),
            ));
        };

        let field_name = Name::new(&edge.field_name).map_err(|_| {
            GapError::new(
                ErrorCode::ValidationError,
                format!("invalid join field name `{}`", edge.field_name),
            )
        })?;
        let obj_mut = src_obj.make_mut();
        obj_mut.fields.entry(field_name.clone()).or_insert_with(|| {
            Node::new(ast::FieldDefinition {
                description: None,
                name: field_name,
                arguments: Vec::new(),
                ty: join_ty,
                directives: ast::DirectiveList::new(),
            })
            .into()
        });
    }

    if let Some(qn) = schema.root_operation(OperationType::Query).cloned() {
        if let Some(ExtendedType::Object(query_obj)) = schema.types.get_mut(qn.as_str()) {
            let query_mut = query_obj.make_mut();
            query_mut.fields.shift_remove("__search");
            query_mut.fields.shift_remove("__metaGraph");
        }
    }

    let owned_schema = std::mem::replace(schema, Schema::new());
    let valid = owned_schema.validate().map_err(|with_errs| {
        let msg = with_errs.errors.iter().next().map_or_else(
            || "schema validation failed after join injection".to_owned(),
            |d| d.to_string(),
        );
        GapError::new(ErrorCode::ValidationError, msg)
    })?;
    let mut validated_inner = valid.into_inner();
    gap_ql::schema::inject_gap_introspection_fields(&mut validated_inner)?;
    *schema = validated_inner;
    Ok(())
}

fn build_touched_surface(
    request_id: &str,
    snapshot: &Snapshot,
    plan: &Plan,
) -> TouchedPlanSurface {
    let mut fields = Vec::new();
    collect_surface_from_node(&plan.root, snapshot, &mut fields);
    TouchedPlanSurface {
        request_id: request_id.to_owned(),
        operation_kind: OpKind::Query,
        plan_policy_version: snapshot.policy_version,
        fields,
    }
}

fn collect_surface_from_node(node: &PlanNode, snapshot: &Snapshot, out: &mut Vec<TouchedFieldRef>) {
    match node {
        PlanNode::Fetch(fetch) => {
            let branch = snapshot.branches.get(&fetch.branch_uid);
            let trust = branch.map_or(TrustTier::T0, |b| b.trust);
            let status = branch.map_or(gap_core::snapshot::BranchStatus::Active, |b| b.status);
            let op_desc = branch.and_then(|b| {
                b.operations
                    .iter()
                    .find(|o| o.kind == OpKind::Query && o.id.name() == fetch.operation)
            });
            let op_id = op_desc.map_or_else(
                || format!("{}.{}", fetch.branch, fetch.operation),
                |o| o.id.as_str().to_owned(),
            );
            let side_effect = op_desc.map_or(SideEffectLevel::None, |o| o.side_effect.level);

            let root_field_def = snapshot
                .schema
                .root_operation(OperationType::Query)
                .and_then(|qn| match snapshot.schema.types.get(qn.as_str()) {
                    Some(ExtendedType::Object(obj)) => obj.fields.get(fetch.operation.as_str()),
                    _ => None,
                });
            let root_nullable = root_field_def.is_none_or(|f| !f.ty.is_non_null());

            let mut res = ResourceAttributes::operation(
                &op_id,
                omni_tenant_id(),
                fetch.branch.as_str(),
                trust,
                side_effect,
            );
            res.status = status;
            res.classification = classification_for_operation(&op_id, &fetch.operation).to_owned();

            out.push(TouchedFieldRef {
                path: fetch.response_key.clone(),
                type_name: "Query".to_owned(),
                field_name: fetch.operation.clone(),
                nullable: root_nullable,
                joined_rhs: false,
                classification: FieldClassification::Normal,
                resource: res,
            });

            if let Some(fdef) = root_field_def {
                let parent_ty = unwrap_schema_named_type(&fdef.ty).as_str();
                collect_selection_surface(
                    &fetch.selection,
                    &fetch.response_key,
                    parent_ty,
                    fetch.branch.as_str(),
                    trust,
                    status,
                    false,
                    snapshot,
                    out,
                );
            }
        }
        PlanNode::Parallel { nodes } | PlanNode::Sequence { nodes } => {
            for child in nodes {
                collect_surface_from_node(child, snapshot, out);
            }
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_selection_surface(
    selection: &[SelectionField],
    prefix_path: &str,
    parent_type: &str,
    default_branch: &str,
    default_trust: TrustTier,
    default_status: gap_core::snapshot::BranchStatus,
    inherited_joined: bool,
    snapshot: &Snapshot,
    out: &mut Vec<TouchedFieldRef>,
) {
    let parent_obj = match snapshot.schema.types.get(parent_type) {
        Some(ExtendedType::Object(o)) => Some(o),
        _ => None,
    };

    for sel in selection {
        if sel.name == "__typename" {
            continue;
        }
        let path = format!("{prefix_path}.{}", sel.response_key());
        let field_def = parent_obj.and_then(|o| o.fields.get(sel.name.as_str()));
        let nullable = field_def.is_none_or(|f| !f.ty.is_non_null());
        let is_pii = field_def.is_some_and(|f| f.directives.has("pii"));
        let classification = if is_pii {
            FieldClassification::Pii
        } else {
            FieldClassification::Normal
        };

        if let Some(edge) = snapshot.joins.lookup(parent_type, &sel.name) {
            let rhs_branch_id = edge.target_operation.branch();
            let rhs_branch = snapshot
                .branches
                .values()
                .find(|b| b.id == rhs_branch_id);
            let rhs_trust = rhs_branch.map_or(default_trust, |b| b.trust);
            let rhs_status = rhs_branch.map_or(default_status, |b| b.status);
            let rhs_op_id = edge.target_operation.as_str().to_owned();

            let mut res = ResourceAttributes::operation(
                &rhs_op_id,
                omni_tenant_id(),
                rhs_branch_id.as_str(),
                rhs_trust,
                SideEffectLevel::None,
            );
            res.status = rhs_status;
            res.classification =
                classification_for_operation(&rhs_op_id, edge.target_operation.name()).to_owned();

            out.push(TouchedFieldRef {
                path: path.clone(),
                type_name: parent_type.to_owned(),
                field_name: sel.name.clone(),
                nullable,
                joined_rhs: true,
                classification,
                resource: res,
            });

            if let Some(fdef) = field_def {
                let child_ty = unwrap_schema_named_type(&fdef.ty).as_str();
                collect_selection_surface(
                    &sel.children,
                    &path,
                    child_ty,
                    rhs_branch_id.as_str(),
                    rhs_trust,
                    rhs_status,
                    true,
                    snapshot,
                    out,
                );
            }
        } else {
            let mut res = ResourceAttributes::operation(
                format!("{parent_type}.{}", sel.name),
                omni_tenant_id(),
                default_branch,
                default_trust,
                SideEffectLevel::None,
            );
            res.status = default_status;
            out.push(TouchedFieldRef {
                path: path.clone(),
                type_name: parent_type.to_owned(),
                field_name: sel.name.clone(),
                nullable,
                joined_rhs: inherited_joined,
                classification,
                resource: res,
            });

            if let Some(fdef) = field_def {
                if !sel.children.is_empty() {
                    let child_ty = unwrap_schema_named_type(&fdef.ty).as_str();
                    collect_selection_surface(
                        &sel.children,
                        &path,
                        child_ty,
                        default_branch,
                        default_trust,
                        default_status,
                        inherited_joined,
                        snapshot,
                        out,
                    );
                }
            }
        }
    }
}

fn set_value_at_dot_path(
    root: &mut JsonValue,
    path: &str,
    replacement: JsonValue,
    skip_if_null: bool,
) {
    let parts: Vec<&str> = path.split('.').filter(|s| !s.is_empty()).collect();
    if parts.is_empty() {
        return;
    }
    set_value_at_path_parts(root, &parts, &replacement, skip_if_null);
}

fn set_value_at_path_parts(
    cur: &mut JsonValue,
    parts: &[&str],
    replacement: &JsonValue,
    skip_if_null: bool,
) {
    match cur {
        JsonValue::Array(items) => {
            for item in items {
                set_value_at_path_parts(item, parts, replacement, skip_if_null);
            }
        }
        JsonValue::Object(map) if !parts.is_empty() => {
            let key = parts[0];
            if parts.len() == 1 {
                if skip_if_null {
                    if map.get(key).is_some_and(|v| !v.is_null()) {
                        map.insert(key.to_owned(), replacement.clone());
                    }
                } else {
                    map.insert(key.to_owned(), replacement.clone());
                }
            } else if let Some(child) = map.get_mut(key) {
                set_value_at_path_parts(child, &parts[1..], replacement, skip_if_null);
            }
        }
        _ => {}
    }
}

fn op_touches_builtin_root(op: &apollo_compiler::executable::Operation) -> bool {
    op.selection_set.selections.iter().any(|sel| match sel {
        Selection::Field(f) => {
            matches!(f.name.as_str(), "gap" | "__search" | "__metaGraph")
        }
        _ => false,
    })
}

pub(crate) fn collect_exec_fields<'a>(
    doc: &'a Valid<ExecutableDocument>,
    selections: &'a [Selection],
    visiting: &mut BTreeSet<&'a str>,
    out: &mut Vec<&'a Field>,
) -> GapResult<()> {
    for sel in selections {
        match sel {
            Selection::Field(f) => out.push(f.as_ref()),
            Selection::InlineFragment(inline) => {
                collect_exec_fields(doc, &inline.selection_set.selections, visiting, out)?;
            }
            Selection::FragmentSpread(spread) => {
                let name = spread.fragment_name.as_str();
                if !visiting.insert(name) {
                    return Err(GapError::new(
                        ErrorCode::CycleUnbounded,
                        format!("cyclic fragment spread `...{name}`"),
                    ));
                }
                if let Some(frag) = doc.fragments.get(&spread.fragment_name) {
                    collect_exec_fields(doc, &frag.selection_set.selections, visiting, out)?;
                }
                visiting.remove(name);
            }
        }
    }
    Ok(())
}

pub(crate) fn resolve_field_arguments_json(
    field: &Field,
    variables: &JsonMap<String, JsonValue>,
) -> GapResult<JsonMap<String, JsonValue>> {
    let mut map = JsonMap::new();
    for arg in &field.arguments {
        let val = resolve_ast_to_json(&arg.value, variables)?;
        map.insert(arg.name.as_str().to_owned(), val);
    }
    Ok(map)
}

fn resolve_ast_to_json(
    value: &ast::Value,
    variables: &JsonMap<String, JsonValue>,
) -> GapResult<JsonValue> {
    match value {
        ast::Value::Null => Ok(JsonValue::Null),
        ast::Value::Boolean(b) => Ok(JsonValue::Bool(*b)),
        ast::Value::Int(i) => {
            let n = i.as_str().parse::<i64>().map_err(|_| {
                GapError::new(ErrorCode::ValidationError, "integer overflows i64")
            })?;
            Ok(JsonValue::from(n))
        }
        ast::Value::Float(f) => {
            let n = f
                .try_to_f64()
                .map_err(|_| GapError::new(ErrorCode::ValidationError, "invalid float literal"))?;
            serde_json::Number::from_f64(n)
                .map(JsonValue::Number)
                .ok_or_else(|| GapError::new(ErrorCode::ValidationError, "non-finite float"))
        }
        ast::Value::String(s) => Ok(JsonValue::String(s.clone())),
        ast::Value::Enum(e) => Ok(JsonValue::String(e.as_str().to_owned())),
        ast::Value::Variable(var) => Ok(variables
            .get(var.as_str())
            .cloned()
            .unwrap_or(JsonValue::Null)),
        ast::Value::List(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(resolve_ast_to_json(item, variables)?);
            }
            Ok(JsonValue::Array(out))
        }
        ast::Value::Object(entries) => {
            let mut map = JsonMap::new();
            for (k, v) in entries {
                map.insert(k.as_str().to_owned(), resolve_ast_to_json(v, variables)?);
            }
            Ok(JsonValue::Object(map))
        }
    }
}

fn ast_args_to_arg_values(field: &Field) -> GapResult<BTreeMap<String, ArgValue>> {
    let mut out = BTreeMap::new();
    for arg in &field.arguments {
        out.insert(arg.name.as_str().to_owned(), ast_to_arg_value(&arg.value)?);
    }
    Ok(out)
}

fn ast_to_arg_value(val: &ast::Value) -> GapResult<ArgValue> {
    match val {
        ast::Value::Variable(v) => Ok(ArgValue::Variable(v.as_str().to_owned())),
        ast::Value::List(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(ast_to_arg_value(item)?);
            }
            Ok(ArgValue::List(out))
        }
        ast::Value::Object(entries) => {
            let mut map = BTreeMap::new();
            for (k, v) in entries {
                map.insert(k.as_str().to_owned(), ast_to_arg_value(v)?);
            }
            Ok(ArgValue::Object(map))
        }
        literal => Ok(ArgValue::Literal(resolve_ast_to_json(
            literal,
            &JsonMap::new(),
        )?)),
    }
}

fn ast_selection_to_plan_fields(selections: &[Selection]) -> Vec<SelectionField> {
    let mut out = Vec::new();
    for sel in selections {
        if let Selection::Field(f) = sel {
            out.push(SelectionField {
                name: f.name.as_str().to_owned(),
                alias: f.alias.as_ref().map(|a| a.as_str().to_owned()),
                type_condition: None,
                directives: Vec::new(),
                children: ast_selection_to_plan_fields(&f.selection_set.selections),
            });
        }
    }
    out
}

fn redact_json_value_with_redactor(redactor: &Redactor, value: &mut JsonValue) {
    redactor.redact_json_registered_secrets(value);
    match value {
        JsonValue::String(s) => {
            *s = redactor.redact_text(s);
        }
        JsonValue::Array(items) => {
            for item in items {
                redact_json_value_with_redactor(redactor, item);
            }
        }
        JsonValue::Object(map) => {
            for v in map.values_mut() {
                redact_json_value_with_redactor(redactor, v);
            }
        }
        _ => {}
    }
}

pub(crate) fn parse_approval_proof_from_extensions(
    extensions: &JsonMap<String, JsonValue>,
) -> Option<ApprovalProof> {
    let obj = extensions
        .get("gap")
        .and_then(|g| g.get("approvalProof"))
        .and_then(JsonValue::as_object)?;

    let approval_id = obj
        .get("approvalId")
        .or_else(|| obj.get("approval_id"))
        .and_then(JsonValue::as_str)?
        .to_owned();
    let decided_by = obj
        .get("decidedBy")
        .or_else(|| obj.get("decided_by"))
        .and_then(JsonValue::as_str)?
        .to_owned();
    let signature = obj
        .get("signature")
        .and_then(JsonValue::as_str)?
        .to_owned();

    let decided_at = if let Some(ts_obj) = obj
        .get("decidedAt")
        .or_else(|| obj.get("decided_at"))
        .and_then(JsonValue::as_object)
    {
        let seconds = ts_obj.get("seconds").and_then(JsonValue::as_i64)?;
        let nanos = ts_obj
            .get("nanos")
            .and_then(JsonValue::as_i64)
            .and_then(|n| i32::try_from(n).ok())
            .unwrap_or(0);
        Some(prost_types::Timestamp { seconds, nanos })
    } else if let Some(ms) = obj
        .get("decidedAtUnixMs")
        .or_else(|| obj.get("decided_at_unix_ms"))
        .and_then(JsonValue::as_i64)
    {
        let secs = ms.div_euclid(1_000);
        let nanos = i32::try_from(ms.rem_euclid(1_000).saturating_mul(1_000_000)).unwrap_or(0);
        Some(prost_types::Timestamp {
            seconds: secs,
            nanos,
        })
    } else {
        None
    };

    Some(ApprovalProof {
        approval_id,
        decided_by,
        decided_at,
        signature,
    })
}

pub(crate) fn approval_proof_to_json(proof: &ApprovalProof) -> JsonValue {
    let decided_at = proof.decided_at.as_ref().map(|t| {
        json!({
            "seconds": t.seconds,
            "nanos": t.nanos,
        })
    });
    json!({
        "approvalId": proof.approval_id,
        "decidedBy": proof.decided_by,
        "decidedAt": decided_at,
        "signature": proof.signature,
    })
}

pub(crate) fn build_call_context(ctx: &RequestContext) -> CallContext {
    CallContext {
        tenant_id: ctx.tenant.as_str().to_owned(),
        request_id: ctx.request_id.to_string(),
        traceparent: format!(
            "00-{}-{}-{:02x}",
            gap_sec::crypto::hex_encode(&ctx.trace.trace_id),
            gap_sec::crypto::hex_encode(&ctx.trace.span_id),
            ctx.trace.trace_flags,
        ),
        deadline_unix_ms: 0,
        remaining_cost_units: 1000,
        principal: None,
        hop_count: u32::from(ctx.hop),
        trace_path: ctx.trace.path.clone(),
        idempotency_key: ctx
            .idempotency_key
            .as_ref()
            .map_or_else(String::new, |k| k.as_str().to_owned()),
        snapshot_generation: ctx.snapshot.generation,
    }
}

pub(crate) fn project_builtin_json(
    schema: &Schema,
    type_name: &str,
    raw: JsonValue,
    selection_set: &SelectionSet,
    document: &Valid<ExecutableDocument>,
    variables: &JsonMap<String, JsonValue>,
) -> JsonValue {
    let Ok(name) = Name::new(type_name) else {
        return raw;
    };
    project_mutation_result(
        schema,
        &Type::Named(name),
        raw,
        Some(selection_set),
        Some(document),
        Some(variables),
    )
}

fn store_caller_from_principal(principal: &Principal) -> StoreCaller {
    let groups = match principal.attrs.get("groups") {
        Some(gap_core::context::AttrValue::List(items)) => items.clone(),
        _ => Vec::new(),
    };
    StoreCaller::new(&principal.id).with_groups(groups)
}

fn meta_graph_to_json(mg: &gap_route::MetaGraphResponse) -> JsonValue {
    let branches: Vec<JsonValue> = mg
        .branches
        .iter()
        .map(|b| {
            json!({
                "id": b.id.as_str(),
                "protocol": protocol_str(b.protocol),
                "trust": trust_str(b.trust),
                "status": branch_status_str(b.status),
                "synopsis": b.synopsis,
                "nodeCategories": b.node_categories,
                "edgePredicates": b.edge_predicates,
                "operationCount": b.operation_count,
                "readOnlyCount": b.read_only_count,
                "mutatingCount": b.mutating_count,
            })
        })
        .collect();
    json!({
        "generation": mg.generation,
        "branches": branches,
        "groupCount": mg.group_count,
        "tokensEstimate": mg.tokens_estimate,
    })
}

fn search_response_to_json(sr: &gap_route::SearchResponse) -> JsonValue {
    let hits: Vec<JsonValue> = sr
        .hits
        .iter()
        .map(|h| {
            json!({
                "score": h.score,
                "kind": match h.kind {
                    ElementKind::Operation => "OPERATION",
                    ElementKind::Type => "TYPE",
                    ElementKind::Field => "FIELD",
                    ElementKind::NodeCategory => "NODE_CATEGORY",
                    ElementKind::Example => "EXAMPLE",
                },
                "name": h.name,
                "path": h.path,
                "branch": h.branch.as_str(),
                "group": h.group.as_ref().map(|g| g.as_str()),
                "description": h.description,
                "sdl": h.sdl,
                "sideEffect": h.side_effect.map(side_effect_str),
                "trust": trust_str(h.trust),
            })
        })
        .collect();
    json!({
        "hits": hits,
        "tokensEstimate": sr.tokens_estimate,
        "abstained": sr.abstained,
    })
}

pub(crate) fn task_status_graphql_str(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Submitted => "SUBMITTED",
        TaskStatus::Working => "WORKING",
        TaskStatus::InputRequired => "INPUT_REQUIRED",
        TaskStatus::AuthRequired => "AUTH_REQUIRED",
        TaskStatus::Completed => "COMPLETED",
        TaskStatus::Failed => "FAILED",
        TaskStatus::Canceled => "CANCELED",
        TaskStatus::Rejected => "REJECTED",
    }
}

fn task_record_or_approval_to_json(
    task: &TaskRecord,
    rejection_reason: Option<&str>,
    last_seq: Option<u64>,
) -> GapResult<JsonValue> {
    if let Ok(mut view) = gap_exec::tasks::TaskView::from_record(task) {
        if let Some(seq) = last_seq {
            view.last_seq = view.last_seq.max(seq);
        }
        return Ok(task_view_to_json(&view));
    }
    if let Ok(pending) = serde_json::from_str::<PendingApproval>(&task.payload_json) {
        let error_json = if task.status == TaskStatus::Rejected {
            Some(json!({
                "code": "GAP_FORBIDDEN",
                "message": rejection_reason.unwrap_or("approval rejected"),
                "retryable": false,
            }))
        } else {
            None
        };
        let fallback_seq = if matches!(
            task.status,
            TaskStatus::InputRequired | TaskStatus::AuthRequired
        ) {
            3
        } else {
            4
        };
        let resolved_seq = last_seq.unwrap_or(fallback_seq);
        return Ok(json!({
            "id": task.task_id.to_string(),
            "contextId": JsonValue::Null,
            "state": task_status_graphql_str(task.status),
            "strategy": "SINGLE",
            "steps": [],
            "artifacts": [],
            "pendingApproval": {
                "id": pending.approval_id.to_string(),
                "action": pending.operation,
                "summary": pending.summary,
                "sideEffect": side_effect_str(pending.side_effect),
                "expiresAt": pending.expires_at.to_string(),
            },
            "createdAt": pending.created_at.to_string(),
            "updatedAt": task.updated_at.to_string(),
            "deadlineAt": pending.expires_at.to_string(),
            "lastSeq": resolved_seq,
            "error": error_json,
        }));
    }
    Err(GapError::new(
        ErrorCode::Internal,
        "corrupt task record payload (neither TaskStatePayload nor PendingApproval)",
    ))
}

fn task_view_to_json(view: &gap_exec::tasks::TaskView) -> JsonValue {
    let steps: Vec<JsonValue> = view
        .steps
        .iter()
        .map(|s| {
            json!({
                "id": s.id,
                "state": task_status_graphql_str(s.state),
                "result": s.result,
                "error": s.error.as_ref().map(|e| json!({
                    "code": e.code,
                    "message": e.message,
                    "retryable": e.retryable,
                })),
            })
        })
        .collect();
    let artifacts: Vec<JsonValue> = view
        .artifacts
        .iter()
        .map(|a| {
            json!({
                "id": a.id,
                "name": a.name,
                "mediaType": a.media_type,
                "data": a.data,
                "uri": a.uri,
                "sha256": a.sha256,
            })
        })
        .collect();
    let pending_approval = view.pending_approval.as_ref().map(|pa| {
        json!({
            "id": pa.id,
            "action": pa.action,
            "summary": pa.summary,
            "sideEffect": pa.side_effect,
            "expiresAt": pa.expires_at.to_string(),
        })
    });
    let error = view.error.as_ref().map(|e| {
        json!({
            "code": e.code,
            "message": e.message,
            "retryable": e.retryable,
        })
    });
    json!({
        "id": view.id.to_string(),
        "contextId": view.context_id,
        "state": task_status_graphql_str(view.state),
        "strategy": match view.strategy {
            gap_exec::tasks::TaskStrategy::Single => "SINGLE",
            gap_exec::tasks::TaskStrategy::Parallel => "PARALLEL",
            gap_exec::tasks::TaskStrategy::Sequential => "SEQUENTIAL",
            gap_exec::tasks::TaskStrategy::Dag => "DAG",
        },
        "steps": steps,
        "artifacts": artifacts,
        "pendingApproval": pending_approval,
        "createdAt": view.created_at.to_string(),
        "updatedAt": view.updated_at.to_string(),
        "deadlineAt": view.deadline_at.map(|d| d.to_string()),
        "lastSeq": view.last_seq,
        "error": error,
    })
}

fn parse_task_status_graphql(s: &str) -> Option<gap_store::tasks::TaskStatus> {
    match s {
        "SUBMITTED" => Some(gap_store::tasks::TaskStatus::Submitted),
        "WORKING" => Some(gap_store::tasks::TaskStatus::Working),
        "INPUT_REQUIRED" => Some(gap_store::tasks::TaskStatus::InputRequired),
        "AUTH_REQUIRED" => Some(gap_store::tasks::TaskStatus::AuthRequired),
        "COMPLETED" => Some(gap_store::tasks::TaskStatus::Completed),
        "FAILED" => Some(gap_store::tasks::TaskStatus::Failed),
        "CANCELED" => Some(gap_store::tasks::TaskStatus::Canceled),
        "REJECTED" => Some(gap_store::tasks::TaskStatus::Rejected),
        _ => None,
    }
}

fn parse_submit_task_input(obj: &JsonMap<String, JsonValue>) -> GapResult<SubmitTaskInput> {
    let strategy = match obj.get("strategy").and_then(JsonValue::as_str) {
        Some("PARALLEL") => gap_exec::tasks::TaskStrategy::Parallel,
        Some("SEQUENTIAL") => gap_exec::tasks::TaskStrategy::Sequential,
        Some("DAG") => gap_exec::tasks::TaskStrategy::Dag,
        _ => gap_exec::tasks::TaskStrategy::Single,
    };
    let steps_arr = obj
        .get("steps")
        .and_then(JsonValue::as_array)
        .ok_or_else(|| GapError::new(ErrorCode::ValidationError, "missing `input.steps`"))?;
    let mut steps = Vec::with_capacity(steps_arr.len());
    for raw_step in steps_arr {
        let step_obj = raw_step
            .as_object()
            .ok_or_else(|| GapError::new(ErrorCode::ValidationError, "step must be an object"))?;
        let id = step_obj
            .get("id")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| GapError::new(ErrorCode::ValidationError, "step missing `id`"))?;
        let deps: Vec<String> = step_obj
            .get("dependsOn")
            .and_then(JsonValue::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let spec = if let Some(gapql) = step_obj.get("gapql").and_then(JsonValue::as_str) {
            let vars = step_obj
                .get("variables")
                .cloned()
                .unwrap_or_else(|| json!({}));
            gap_exec::tasks::TaskStepSpec::gapql(id, gapql, vars).with_depends_on(deps)
        } else if let Some(del) = step_obj.get("delegate").and_then(JsonValue::as_object) {
            let branch = del
                .get("branch")
                .and_then(JsonValue::as_str)
                .ok_or_else(|| {
                    GapError::new(ErrorCode::ValidationError, "delegate missing branch")
                })?;
            let msg = del
                .get("message")
                .cloned()
                .unwrap_or_else(|| json!({}));
            gap_exec::tasks::TaskStepSpec::delegate(id, branch, "", msg).with_depends_on(deps)
        } else {
            return Err(GapError::new(
                ErrorCode::ValidationError,
                "TaskStepInput must specify either `gapql` or `delegate`",
            ));
        };
        steps.push(spec);
    }

    Ok(SubmitTaskInput {
        context_id: obj
            .get("contextId")
            .and_then(JsonValue::as_str)
            .map(str::to_owned),
        goal: obj
            .get("goal")
            .and_then(JsonValue::as_str)
            .map(str::to_owned),
        strategy,
        steps,
        deadline_ms: obj.get("deadlineMs").and_then(JsonValue::as_u64),
        idempotency_key: obj
            .get("idempotencyKey")
            .and_then(JsonValue::as_str)
            .map(str::to_owned),
        saga: obj.get("saga").and_then(JsonValue::as_bool).unwrap_or(false),
    })
}

fn unwrap_schema_named_type(mut ty: &Type) -> &Name {
    loop {
        match ty {
            Type::Named(n) | Type::NonNullNamed(n) => return n,
            Type::List(inner) | Type::NonNullList(inner) => ty = inner.as_ref(),
        }
    }
}

pub(crate) fn error_graphql_response(generation: u64, err: GapError) -> GraphqlResponse {
    errors_graphql_response(generation, vec![err])
}

fn errors_graphql_response(generation: u64, errors: Vec<GapError>) -> GraphqlResponse {
    let mut exts = JsonMap::new();
    exts.insert(
        "gap".to_owned(),
        json!({ "generation": generation, "partial": false }),
    );
    GraphqlResponse {
        data: None,
        errors,
        extensions: exts,
    }
}

const fn root_type_for_op_kind(kind: OpKind) -> &'static str {
    match kind {
        OpKind::Query => "Query",
        OpKind::Mutation => "Mutation",
        OpKind::Subscription => "Subscription",
        OpKind::Task => "Task",
    }
}

const fn side_effect_str(se: SideEffectLevel) -> &'static str {
    match se {
        SideEffectLevel::None => "NONE",
        SideEffectLevel::Reversible => "REVERSIBLE",
        SideEffectLevel::Irreversible => "IRREVERSIBLE",
        SideEffectLevel::Unknown => "UNKNOWN",
    }
}

const fn trust_str(t: TrustTier) -> &'static str {
    match t {
        TrustTier::T0 => "T0",
        TrustTier::T1 => "T1",
        TrustTier::T2 => "T2",
    }
}

const fn protocol_str(p: Protocol) -> &'static str {
    match p {
        Protocol::Sql => "SQL",
        Protocol::Rest => "REST",
        Protocol::Grpc => "GRPC",
        Protocol::Graphql => "GRAPHQL",
        Protocol::Mcp => "MCP",
        Protocol::A2a => "A2A",
        Protocol::Cli => "CLI",
        Protocol::CodeGraph => "CODE_GRAPH",
        Protocol::Custom => "CUSTOM",
    }
}

const fn branch_status_str(s: gap_core::snapshot::BranchStatus) -> &'static str {
    match s {
        gap_core::snapshot::BranchStatus::Active => "ACTIVE",
        gap_core::snapshot::BranchStatus::Drift => "DRIFT",
        gap_core::snapshot::BranchStatus::Quarantined => "QUARANTINED",
        gap_core::snapshot::BranchStatus::Disabled => "DISABLED",
    }
}

#[allow(dead_code)]
const _SNAPSHOT_VER_ASSERT: u32 = SNAPSHOT_FORMAT_VERSION;

fn ensure_embedded_policy_files(policy_dir: &std::path::Path) -> GapResult<()> {
    std::fs::create_dir_all(policy_dir).map_err(|err| {
        GapError::new(
            ErrorCode::Internal,
            format!(
                "failed to create embedded policy directory `{}`: {err}",
                policy_dir.display()
            ),
        )
    })?;
    write_private_policy_file(&policy_dir.join("schema.cedarschema"), &omni_cedar_schema())?;
    write_private_policy_file(
        &policy_dir.join("auto-approve.cedar"),
        OMNI_AUTO_APPROVE_POLICIES,
    )?;
    Ok(())
}

fn write_private_policy_file(path: &std::path::Path, contents: &str) -> GapResult<()> {
    use std::io::Write;
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(GapError::new(
                ErrorCode::ValidationError,
                format!("refusing symlink at policy path `{}`", path.display()),
            ));
        }
    }
    let tmp = path.with_extension("tmp");
    if let Ok(meta) = std::fs::symlink_metadata(&tmp) {
        if meta.file_type().is_symlink() {
            return Err(GapError::new(
                ErrorCode::ValidationError,
                format!("refusing symlink at temp policy path `{}`", tmp.display()),
            ));
        }
        let _ = std::fs::remove_file(&tmp);
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&tmp).map_err(|err| {
        GapError::new(
            ErrorCode::Internal,
            format!(
                "failed to create temp policy file `{}`: {err}",
                tmp.display()
            ),
        )
    })?;
    f.write_all(contents.as_bytes()).map_err(|err| {
        GapError::new(
            ErrorCode::Internal,
            format!("failed to write policy file `{}`: {err}", path.display()),
        )
    })?;
    f.sync_all().map_err(|err| {
        GapError::new(
            ErrorCode::Internal,
            format!("failed to flush policy file `{}`: {err}", path.display()),
        )
    })?;
    drop(f);
    std::fs::rename(&tmp, path).map_err(|err| {
        GapError::new(
            ErrorCode::Internal,
            format!(
                "failed to promote policy file `{}`: {err}",
                path.display()
            ),
        )
    })?;
    Ok(())
}
