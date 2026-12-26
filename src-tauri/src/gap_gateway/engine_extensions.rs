//! Extended GAP engine capabilities (`engine.rs` modular companion):
//! - Apollo APQ (`OmniPersistedOpStore`, `GQL-061`)
//! - Signed Ed25519 `ExecutionReceipt` (`REC-009`)
//! - Rule-of-Two `SessionRiskTracker` integration (`SEC-084`, `FLOW-008`)
//! - `Query.gap.decide` (`GQL-025`, `RTE-049`, `INV-17`)
//! - `Query.gap.pipeline` & `Mutation.gap.runPipeline` (`FLOW-001`..`FLOW-012`)
//! - Live `Subscription` streaming via `ConnectorRegistry::open_subscribe` (`GQLX-009`)
//! - Durable `OmniDelegatedStepClient` routing `media` + `librarian`/`omni-music` (`RUN-082`)

use std::collections::{BTreeMap, BTreeSet};
use std::pin::Pin;
use std::sync::{Arc, Mutex, RwLock, Weak};
use std::time::Duration;

use apollo_compiler::ast::OperationType;
use apollo_compiler::executable::{Field, Selection, SelectionSet};
use apollo_compiler::schema::ExtendedType;
use apollo_compiler::validation::Valid;
use apollo_compiler::ExecutableDocument;
use futures_util::stream::{self, Stream, StreamExt};
use gap_core::clock::Clock;
use gap_core::config::OperationMode;
use gap_core::context::{Principal, PrincipalKind, RequestContext};
use gap_core::decision::{
    DecideBatchRequest, DecisionCriterionInput, DecisionQuestionInput, DecisionQuestionKind,
};
use gap_core::error::{ErrorCode, GapError, GapResult};
use gap_core::ids::{BranchUid, TaskId};
use gap_core::snapshot::{FieldCoordinate, OpKind, SideEffectLevel, TrustTier};
use gap_core::traits::GraphqlResponse;
use gap_exec::pipeline::{
    bindings::serde_to_gap_json, PipelineExecContext, PipelineExecResult, PipelineExecutor,
    PipelineRuntimeDeps,
};
use gap_exec::subscribe::{
    start_branch_subscription, BranchSubscriptionItem, BranchSubscriptionSpec,
    SubscriptionEventAuthorizer,
};
use gap_exec::tasks::{
    DelegateStartResult, DelegatedStepClient, TaskArtifactView, TaskErrorView, TaskFuture,
};
use gap_exec::ExecLimits;
use gap_ngc_sdk::connector::CallScope;
use gap_ngc_sdk::error::{json_map_to_prost_struct, prost_struct_to_json_map};
use gap_plan::ir::PlanNode;
use gap_plan::{plan_pipeline_operation, PlanConfig};
use gap_proto::ngc::v1::{
    ApprovalProof, CancelTaskRequest, GetTaskRequest, MutateRequest, Selection as ProtoSelection,
    SelectionField as ProtoSelectionField, StartTaskRequest, TaskState as ProtoTaskState,
    TaskStatus as ProtoTaskStatus,
};
use gap_ql::persisted::{
    resolve_persisted_operation, InMemoryPersistedStore, PersistedOperationId,
    PersistedOperationStore, ResolvedDocument,
};
use gap_ql::{PipelineStepStatus, ValidatedOperation};
use gap_sec::audit::compute_chain_commitment;
use gap_sec::audit::receipt::{
    canonical_receipt_args_hash, canonical_receipt_result_hash, pseudonymize_actor_id,
    sign_execution_receipt, ActorPrincipalKind, ApprovalProofRef, ReceiptBranchBinding,
    ReceiptCredentialSubject, ReceiptDecision, TaintSummary, UnsignedExecutionReceipt,
};
use gap_sec::authn::crypto::blake3_hash;
use gap_sec::authz::{
    AuthzAction, AuthzContext, CompiledPolicySet, DecisionKind, ResourceAttributes,
};
use gap_sec::crypto::hex_encode;
use gap_sec::session_risk::{
    derive_fallback_context_id, ActionRiskContribution, SessionRiskConfig, SessionRiskKey,
    SessionRiskTracker, RULE_OF_TWO_HIGH_RISK_SCORE,
};
use gap_store::audit::{chain_storage_key, AuditChain, AuditEntry, AuditLog};
use gap_store::idempotency::IdempotencyStore;
use gap_store::tasks::{
    TaskEventRecord, TaskRecord, TaskStatus, TaskStore, TaskTransitionRequest,
};
use gap_store::ContextStore;
use serde_json::{json, Map as JsonMap, Value as JsonValue};
use tokio::task::AbortHandle;
use tokio::time::Instant as TokioInstant;
use tokio_util::sync::CancellationToken;

use crate::agent::AgentChatInput;
use crate::gap_gateway::caller_ctx::{omni_tenant_id, OmniCallerCtx};
use crate::gap_gateway::engine::{
    build_call_context, collect_exec_fields, error_graphql_response,
    parse_approval_proof_from_extensions, resolve_field_arguments_json, task_status_graphql_str,
    OmniGapEngine, OmniGapEngineInner,
};
use crate::gap_gateway::visibility::{classification_for_operation, OmniVisibility};

const OMNI_RECEIPT_ISSUER: &str = "did:web:omni-music.gap.local";
const OMNI_RECEIPT_VERIFICATION_METHOD: &str = "did:web:omni-music.gap.local#gw-ed25519-1";
const DELEGATED_LIBRARIAN_KIND: &str = "delegated_librarian_task";

/// Pre-populated core read/mutation GraphQL documents for Apollo APQ (`GQL-061`).
const PREPOPULATED_APQ_DOCS: &[&str] = &[
    "query { getTracks { id title artist album duration cover_url file_path is_favorite play_count genre source_type video_id year } }",
    "query { getPlaylists { id name description cover_url created_at } }",
    "query { getFavoriteTracks { id title artist album duration cover_url file_path is_favorite play_count genre source_type video_id year } }",
    "query { getPlaybackHistory { id title artist album duration cover_url file_path is_favorite play_count genre source_type video_id year } }",
    "query { getDailyMix { id title artist album duration cover_url file_path is_favorite play_count genre source_type video_id year } }",
    "query { getFocusSpace { id title artist album duration cover_url file_path is_favorite play_count genre source_type video_id year } }",
    "query { getWorkoutSpace { id title artist album duration cover_url file_path is_favorite play_count genre source_type video_id year } }",
    "query { getRelaxSpace { id title artist album duration cover_url file_path is_favorite play_count genre source_type video_id year } }",
    "query { getPlaybackState { device_id device_name position_seconds duration_seconds is_playing volume shuffle repeat_mode updated_at updated_at_ms track { id title artist album duration cover_url } } }",
    "query { getAuthInfo { permission is_guest } }",
    "query { getEqPresets { id name gains is_custom } }",
    "query { roomList { id name visibility member_count playback_mode } }",
    "query { getAgentMemories { id type content created_at trackId scope contextNodeId } }",
    "query ($query: String!) { searchTracks(query: $query) { id title artist album duration } }",
    "mutation ($trackId: ID!) { toggleFavorite(trackId: $trackId) }",
];

/// Thread-safe Apollo APQ store (`GQL-061`).
///
/// Pre-populated at startup with core read & mutation queries; runtime registration is strictly
/// restricted to verified local desktop admins holding `host:desktop` (`AdminSchema`).
#[derive(Debug, Default)]
pub struct OmniPersistedOpStore {
    inner: RwLock<InMemoryPersistedStore>,
}

impl OmniPersistedOpStore {
    /// Creates an APQ store pre-populated with core Omni Music operations.
    #[must_use]
    pub fn new() -> Self {
        let mut store = InMemoryPersistedStore::new();
        for doc in PREPOPULATED_APQ_DOCS {
            store.register(*doc);
        }
        Self {
            inner: RwLock::new(store),
        }
    }

    /// Registers a persisted GraphQL document without policy checks (startup / internal tests).
    pub fn register_internal(&self, document: impl Into<String>) -> GapResult<PersistedOperationId> {
        let mut guard = self.inner.write().map_err(|_| {
            GapError::new(ErrorCode::Internal, "persisted operation store lock poisoned")
        })?;
        Ok(guard.register(document))
    }

    /// Registers a persisted GraphQL document for verified local desktop administrators only.
    pub fn register_admin_operation(
        &self,
        policy: &CompiledPolicySet,
        audit: &dyn AuditLog,
        clock: &dyn Clock,
        ctx: &RequestContext,
        authz_ctx: &AuthzContext,
        document: &str,
    ) -> GapResult<PersistedOperationId> {
        let is_desktop_human = ctx.principal.kind == PrincipalKind::Human
            && ctx.principal.scopes.contains("host:desktop");
        let res = ResourceAttributes::operation(
            "gap.registerPersistedOperation",
            omni_tenant_id(),
            "system",
            TrustTier::T0,
            SideEffectLevel::Reversible,
        );
        let eval = policy.evaluate_single(&ctx.principal, AuthzAction::AdminSchema, &res, authz_ctx);
        if !is_desktop_human || eval.decision != DecisionKind::Allow {
            return Err(GapError::new(
                ErrorCode::Forbidden,
                "only local host:desktop administrators may register persisted GraphQL operations",
            ));
        }

        let op_id = {
            let mut guard = self.inner.write().map_err(|_| {
                GapError::new(ErrorCode::Internal, "persisted operation store lock poisoned")
            })?;
            guard.register(document)
        };

        let entry = AuditEntry {
            ts: clock.now_timestamp(),
            actor_chain: vec![ctx.principal.id.clone()],
            action: "admin.registerPersistedOperation".to_owned(),
            resource: op_id.as_str().to_owned(),
            decision: "ALLOW".to_owned(),
            details_json: json!({
                "operationId": op_id.as_str(),
                "documentBytes": document.len(),
            })
            .to_string(),
        };
        let _ = audit.append_chain(&AuditChain::Tenant(ctx.tenant_scope()), &entry);
        Ok(op_id)
    }

    /// Resolves `query` and/or Apollo APQ `extensions.persistedQuery` against the store.
    pub fn resolve_request(
        &self,
        query: Option<&str>,
        extensions: Option<&JsonMap<String, JsonValue>>,
    ) -> GapResult<ResolvedDocument> {
        resolve_persisted_operation(query, extensions, self).map_err(|err| {
            if err.code() == ErrorCode::PersistedOperationNotFound
                && !err.message().contains("PersistedQueryNotFound")
            {
                GapError::new(
                    ErrorCode::PersistedOperationNotFound,
                    format!("PersistedQueryNotFound: {}", err.message()),
                )
            } else {
                err
            }
        })
    }
}

impl PersistedOperationStore for OmniPersistedOpStore {
    fn get_document(&self, id: &PersistedOperationId) -> Option<String> {
        self.inner.read().ok().and_then(|g| g.get_document(id))
    }

    fn contains(&self, id: &PersistedOperationId) -> bool {
        self.inner.read().ok().is_some_and(|g| g.contains(id))
    }
}

/// Evaluates Rule-of-Two session risk for a single GraphQL operation (`SEC-084`, `FLOW-008`).
pub(crate) fn evaluate_operation_session_risk(
    tracker: &SessionRiskTracker,
    ctx: &RequestContext,
    caller_ctx: &OmniCallerCtx,
    clock_ms: i64,
    op: &apollo_compiler::executable::Operation,
    validated: &ValidatedOperation,
) -> (AuthzContext, TaintSummary) {
    let mut authz_ctx = AuthzContext::from_request(ctx, clock_ms, 0);

    let mut fields = Vec::new();
    let mut visiting = BTreeSet::new();
    let _ = collect_exec_fields(
        &validated.document,
        &op.selection_set.selections,
        &mut visiting,
        &mut fields,
    );

    let root_name = match op.operation_type {
        OperationType::Query => "Query",
        OperationType::Mutation => "Mutation",
        OperationType::Subscription => "Subscription",
    };

    let mut touches_t2 = false;
    let mut accesses_sensitive = false;
    let mut max_side_effect = SideEffectLevel::None;

    for field in &fields {
        let fname = field.name.as_str();
        let coord = FieldCoordinate::new(root_name, fname);
        if let Some(uid) = ctx.snapshot.ownership.owner(&coord) {
            if let Some(bd) = ctx.snapshot.branches.get(&uid) {
                if bd.trust == TrustTier::T2 {
                    touches_t2 = true;
                }
                let qop = format!("{}.{fname}", bd.id.as_str());
                let cls = classification_for_operation(&qop, fname);
                if ActionRiskContribution::is_sensitive_classification(cls)
                    || cls == "host:desktop"
                {
                    accesses_sensitive = true;
                }
                if op.operation_type == OperationType::Mutation {
                    let se = bd
                        .operations
                        .iter()
                        .find(|o| o.kind == OpKind::Mutation && o.id.name() == fname)
                        .map_or(SideEffectLevel::Reversible, |o| o.side_effect.level);
                    max_side_effect = merge_side_effect(max_side_effect, se);
                }
            }
        }
    }

    if op.operation_type == OperationType::Mutation && max_side_effect == SideEffectLevel::None {
        max_side_effect = SideEffectLevel::Reversible;
    }

    let mut taint_summary = TaintSummary {
        untrusted_input: touches_t2 || caller_ctx.taint_risk_score >= RULE_OF_TWO_HIGH_RISK_SCORE,
        sensitive_access: accesses_sensitive,
        side_effect: max_side_effect != SideEffectLevel::None,
    };

    let explicit_high_taint = caller_ctx.taint_risk_score >= RULE_OF_TWO_HIGH_RISK_SCORE;
    if explicit_high_taint {
        authz_ctx.risk_score = authz_ctx.risk_score.max(caller_ctx.taint_risk_score);
        authz_ctx.tainted_dataflow = true;
    } else if caller_ctx.taint_risk_score > 0 {
        authz_ctx.risk_score = authz_ctx.risk_score.max(caller_ctx.taint_risk_score);
    }

    // Track per `(tenant, principal.id, session_id)` for autonomous agents & federated peers
    // (never block untouched Desktop UI clicks on `PrincipalKind::Human` when taint_risk_score < 100).
    let is_agent_or_service = matches!(
        ctx.principal.kind,
        PrincipalKind::Agent | PrincipalKind::Service
    );
    if is_agent_or_service {
        let context_id = derive_session_context_id(ctx, caller_ctx);
        let key = SessionRiskKey {
            tenant: ctx.tenant.clone(),
            principal_id: ctx.principal.id.clone(),
            context_id,
        };
        let contribution = ActionRiskContribution {
            ingests_untrusted: touches_t2 || explicit_high_taint,
            accesses_sensitive,
            side_effect: max_side_effect,
        };
        let assessment = tracker.evaluate_and_update(&key, contribution, true);
        taint_summary.untrusted_input |= assessment.effective_flags.a_ingested_untrusted;
        taint_summary.sensitive_access |= assessment.effective_flags.b_accessed_sensitive;
        taint_summary.side_effect |= assessment.effective_flags.c_external_side_effect;

        if assessment.tainted_dataflow || assessment.requires_human_approval {
            authz_ctx.risk_score = authz_ctx.risk_score.max(RULE_OF_TWO_HIGH_RISK_SCORE);
            authz_ctx.tainted_dataflow = true;
        } else {
            authz_ctx.risk_score = authz_ctx.risk_score.max(assessment.risk_score);
        }
    }

    (authz_ctx, taint_summary)
}

pub(crate) fn derive_session_context_id(
    ctx: &RequestContext,
    caller_ctx: &OmniCallerCtx,
) -> String {
    let raw_session = caller_ctx
        .paired_device_id
        .as_deref()
        .filter(|s| !s.is_empty())
        .map_or_else(|| caller_ctx.client_ip.to_string(), str::to_owned);
    derive_fallback_context_id(&ctx.tenant, &ctx.principal.id, &raw_session)
}

const fn merge_side_effect(a: SideEffectLevel, b: SideEffectLevel) -> SideEffectLevel {
    use SideEffectLevel::{Irreversible, None, Reversible, Unknown};
    match (a, b) {
        (Unknown, _) | (_, Unknown) => Unknown,
        (Irreversible, _) | (_, Irreversible) => Irreversible,
        (Reversible, _) | (_, Reversible) => Reversible,
        (None, None) => None,
    }
}

/// Returns `true` when the request asks for a signed Ed25519 `ExecutionReceipt` (`REC-009`).
pub(crate) fn request_wants_execution_receipt(extensions: &JsonMap<String, JsonValue>) -> bool {
    let Some(gap_obj) = extensions.get("gap").and_then(JsonValue::as_object) else {
        return false;
    };
    if gap_obj
        .get("executionReceipt")
        .and_then(JsonValue::as_bool)
        .unwrap_or(false)
    {
        return true;
    }
    gap_obj
        .get("features")
        .and_then(JsonValue::as_array)
        .is_some_and(|arr| {
            arr.iter()
                .any(|v| v.as_str() == Some("executionReceipt"))
        })
}

/// Bundled metadata required to sign an `ExecutionReceipt` (`REC-009`).
pub(crate) struct ReceiptAttachInput<'a> {
    pub engine: &'a OmniGapEngine,
    pub ctx: &'a RequestContext,
    pub req_extensions: &'a JsonMap<String, JsonValue>,
    pub query_text: &'a str,
    pub variables: &'a JsonMap<String, JsonValue>,
    pub op: Option<&'a apollo_compiler::executable::Operation>,
    pub validated: Option<&'a ValidatedOperation>,
    pub taint_summary: TaintSummary,
    pub approval_proof: Option<&'a ApprovalProof>,
}

/// Signs and attaches a W3C VC v2.0 Ed25519 `ExecutionReceipt` under `resp.extensions.gap.receipt` (`REC-009`).
pub(crate) fn attach_signed_execution_receipt(
    input: ReceiptAttachInput<'_>,
    resp: &mut GraphqlResponse,
) {
    if !request_wants_execution_receipt(input.req_extensions) {
        return;
    }

    // If `gap.pipeline` / `gap.runPipeline` already produced a signed receipt via `PipelineExecutor`,
    // keep it in place rather than overwriting.
    let already_present = resp
        .extensions
        .get("gap")
        .and_then(JsonValue::as_object)
        .and_then(|g| g.get("receipt"))
        .is_some_and(|r| r.is_object());
    if already_present {
        return;
    }

    let ok_receipt = build_signed_execution_receipt(&input, resp);
    if let Ok(receipt_json) = ok_receipt {
        let gap_ext = resp
            .extensions
            .entry("gap".to_owned())
            .or_insert_with(|| json!({ "generation": input.ctx.snapshot.generation }));
        if let Some(obj) = gap_ext.as_object_mut() {
            obj.insert("receipt".to_owned(), receipt_json);
        }
    }
}

fn build_signed_execution_receipt(
    input: &ReceiptAttachInput<'_>,
    resp: &GraphqlResponse,
) -> GapResult<JsonValue> {
    let engine = input.engine;
    let ctx = input.ctx;
    let query_text = input.query_text;
    let variables = input.variables;
    let op = input.op;
    let validated = input.validated;
    let taint_summary = input.taint_summary;
    let approval_proof = input.approval_proof;
    let now = engine.clock().now_timestamp();
    let tenant_scope = ctx.tenant_scope();
    let salt = tenant_receipt_salt(engine);
    let storage_key = chain_storage_key(&AuditChain::Tenant(tenant_scope.clone()));
    let audit_chain_commitment = hex_encode(&compute_chain_commitment(&salt, &storage_key));

    let mut actor_chain = Vec::with_capacity(1 + ctx.principal.delegation.len());
    for d in &ctx.principal.delegation {
        actor_chain.push(pseudonymize_actor_id(
            map_actor_kind(d.kind),
            &d.id,
            &salt,
        ));
    }
    actor_chain.push(pseudonymize_actor_id(
        map_actor_kind(ctx.principal.kind),
        &ctx.principal.id,
        &salt,
    ));

    let op_label = op
        .and_then(|o| o.name.as_ref().map(|n| n.as_str().to_owned()))
        .unwrap_or_else(|| match op.map(|o| o.operation_type) {
            Some(OperationType::Mutation) => "mutation".to_owned(),
            Some(OperationType::Subscription) => "subscription".to_owned(),
            _ => "query".to_owned(),
        });

    let args_val = JsonValue::Object(variables.clone());
    let args_gap = serde_to_gap_json(&args_val, 0).map_err(GapError::from)?;
    let args_hash = hex_encode(&canonical_receipt_args_hash(&op_label, &args_gap)?);

    let data_val = resp.data.clone().unwrap_or(JsonValue::Null);
    let errs_val = if resp.errors.is_empty() {
        JsonValue::Null
    } else {
        serde_json::to_value(&resp.errors).unwrap_or(JsonValue::Null)
    };
    let data_gap = serde_to_gap_json(&data_val, 0).map_err(GapError::from)?;
    let errs_gap = serde_to_gap_json(&errs_val, 0).map_err(GapError::from)?;
    let result_hash = hex_encode(&canonical_receipt_result_hash(&data_gap, Some(&errs_gap))?);

    let mut branches = collect_touched_branch_bindings(ctx, op, validated);
    if branches.is_empty() {
        branches.push(ReceiptBranchBinding {
            branch_uid: BranchUid::from_unix_ms(0, [0; 10]).to_string(),
            branch_id: "gap".to_owned(),
            trust_tier: "T0".to_owned(),
            spec_hash: "0".repeat(64),
            pinned_desc_hash: "0".repeat(64),
            operation_id: op_label.clone(),
            operation_desc_hash: "0".repeat(64),
        });
    }

    let decision = if resp.errors.is_empty() {
        ReceiptDecision::Allow
    } else if resp.data.as_ref().is_some_and(|d| !d.is_null()) {
        ReceiptDecision::PartialAllow
    } else {
        ReceiptDecision::Deny
    };

    let plan_hash_hex = hex_encode(&blake3_hash(query_text.as_bytes()));
    let approval_proof_ref = approval_proof.map(|proof| {
        let decided_at = proof
            .decided_at
            .as_ref()
            .and_then(|ts| {
                let total_nanos = (i128::from(ts.seconds) * 1_000_000_000) + i128::from(ts.nanos);
                gap_core::clock::Timestamp::from_unix_nanos(total_nanos).ok()
            })
            .unwrap_or(now)
            .to_string();
        ApprovalProofRef {
            approval_id: proof.approval_id.clone(),
            decided_by: pseudonymize_actor_id(ActorPrincipalKind::Human, &proof.decided_by, &salt),
            decided_at,
            approval_signature_hash: hex_encode(&blake3_hash(proof.signature.as_bytes())),
        }
    });

    let audit_entry = AuditEntry {
        ts: now,
        actor_chain: actor_chain.clone(),
        action: op_label.clone(),
        resource: format!("graphql:{plan_hash_hex}"),
        decision: decision.as_str().to_owned(),
        details_json: json!({
            "plan_hash": plan_hash_hex,
            "args_hash": args_hash,
            "result_hash": result_hash,
            "taint": {
                "untrusted": taint_summary.untrusted_input,
                "sensitive": taint_summary.sensitive_access,
                "side_effect": taint_summary.side_effect,
            }
        })
        .to_string(),
    };
    let rec = engine
        .stores()
        .audit
        .append_chain(&AuditChain::Tenant(tenant_scope), &audit_entry)
        .map_err(|e| GapError::new(ErrorCode::Internal, format!("audit append failed: {e}")))?;

    let policy = engine.policy();
    let request_id_str = ctx.request_id.to_string();
    let subject = ReceiptCredentialSubject {
        id: format!("urn:gap:exec:{request_id_str}"),
        audit_chain_commitment,
        request_id: request_id_str,
        snapshot_generation: ctx.snapshot.generation,
        branch_set_hash: hex_encode(&ctx.snapshot.branch_set_hash),
        plan_hash: plan_hash_hex,
        policy_version_u64: policy.policy_version_u64(),
        policy_version_hex: policy.policy_version_hex().to_owned(),
        decision,
        actor_chain,
        approval_proof_ref,
        branches,
        args_hash,
        result_hash,
        taint_summary: Some(taint_summary),
        audit_seq: rec.seq,
        audit_prev_hash: hex_encode(&rec.prev_hash),
        audit_record_hash: hex_encode(&rec.hash),
        anchor_proof: None,
        sub_receipts: None,
    };

    let unsigned = UnsignedExecutionReceipt {
        id: None,
        issuer: OMNI_RECEIPT_ISSUER.to_owned(),
        valid_from: now,
        credential_subject: subject,
    };
    let signed = sign_execution_receipt(
        unsigned,
        &engine.stores().approval_signing_key,
        OMNI_RECEIPT_VERIFICATION_METHOD,
        now,
        Some(engine.redactor().as_ref()),
    )?;
    let json_str = signed.to_json_string()?;
    serde_json::from_str(&json_str).map_err(|e| {
        GapError::new(
            ErrorCode::Internal,
            format!("parse signed execution receipt JSON: {e}"),
        )
    })
}

fn tenant_receipt_salt(engine: &OmniGapEngine) -> [u8; 32] {
    blake3_hash(
        format!(
            "omni-receipt-salt-v1:{}",
            engine.stores().gap_dir.to_string_lossy()
        )
        .as_bytes(),
    )
}

fn collect_touched_branch_bindings(
    ctx: &RequestContext,
    op: Option<&apollo_compiler::executable::Operation>,
    validated: Option<&ValidatedOperation>,
) -> Vec<ReceiptBranchBinding> {
    let (Some(op), Some(validated)) = (op, validated) else {
        return Vec::new();
    };
    let mut fields = Vec::new();
    let mut visiting = BTreeSet::new();
    if collect_exec_fields(
        &validated.document,
        &op.selection_set.selections,
        &mut visiting,
        &mut fields,
    )
    .is_err()
    {
        return Vec::new();
    }
    let root_name = match op.operation_type {
        OperationType::Query => "Query",
        OperationType::Mutation => "Mutation",
        OperationType::Subscription => "Subscription",
    };

    let mut map = BTreeMap::new();
    for field in fields {
        let fname = field.name.as_str();
        let coord = FieldCoordinate::new(root_name, fname);
        let Some(uid) = ctx.snapshot.ownership.owner(&coord) else {
            continue;
        };
        let Some(bd) = ctx.snapshot.branches.get(&uid) else {
            continue;
        };
        let target_kind = match op.operation_type {
            OperationType::Query => OpKind::Query,
            OperationType::Mutation => OpKind::Mutation,
            OperationType::Subscription => OpKind::Subscription,
        };
        let od = bd
            .operations
            .iter()
            .find(|o| o.kind == target_kind && o.id.name() == fname);
        let operation_id = od.map_or_else(
            || format!("{}.{fname}", bd.id.as_str()),
            |o| o.id.as_str().to_owned(),
        );
        let binding = ReceiptBranchBinding {
            branch_uid: uid.to_string(),
            branch_id: bd.id.as_str().to_owned(),
            trust_tier: match bd.trust {
                TrustTier::T0 => "T0",
                TrustTier::T1 => "T1",
                TrustTier::T2 => "T2",
            }
            .to_owned(),
            spec_hash: hex_encode(&bd.spec_hash),
            pinned_desc_hash: hex_encode(&bd.pinned_desc_hash),
            operation_id: operation_id.clone(),
            operation_desc_hash: od.map_or_else(|| "0".repeat(64), |o| hex_encode(&o.desc_hash)),
        };
        map.entry((binding.branch_id.clone(), operation_id))
            .or_insert(binding);
    }
    map.into_values().collect()
}

const fn map_actor_kind(kind: PrincipalKind) -> ActorPrincipalKind {
    match kind {
        PrincipalKind::Human => ActorPrincipalKind::Human,
        PrincipalKind::Agent => ActorPrincipalKind::Agent,
        PrincipalKind::Service => ActorPrincipalKind::Service,
    }
}

/// Executes official `GQL-025` `Query.gap.decide(input: DecideInput!): DecisionBatch!`
/// (`RTE-049`, `RTE-050`, `INV-17`), authorized under Cedar `Action::"Discover"`.
///
/// Delegates evaluation to [`OmniGapEngine::decide`] (`EmbeddedGateway::decide` ->
/// `OmniDecisionService`), returning `UNAVAILABLE`/`DEGRADED` with `outputTokens: 0` cleanly
/// when System-1 is disabled or offline (`INV-17`).
pub(crate) async fn exec_gap_decide(
    engine: &OmniGapEngine,
    ctx: &RequestContext,
    field: &Field,
    variables: &JsonMap<String, JsonValue>,
    authz_ctx: &AuthzContext,
) -> GapResult<JsonValue> {
    const MAX_QUESTIONS: usize = 64;
    const MAX_CRITERIA: usize = 32;
    const MAX_STATE_BYTES: usize = 32_768;

    let res = ResourceAttributes::operation(
        "gap.decide",
        omni_tenant_id(),
        "gap",
        TrustTier::T0,
        SideEffectLevel::None,
    );
    if engine
        .policy()
        .evaluate_single(&ctx.principal, AuthzAction::Discover, &res, authz_ctx)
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
    let raw_state = input_obj
        .get("state")
        .ok_or_else(|| GapError::new(ErrorCode::ValidationError, "missing `input.state`"))?;
    let sanitized_state = sanitize_decide_json_value(raw_state);
    let state_jcs = serde_json::to_string(&sanitized_state).map_err(|err| {
        GapError::new(
            ErrorCode::ValidationError,
            format!("failed to serialize `input.state`: {err}"),
        )
    })?;
    if state_jcs.len() > MAX_STATE_BYTES {
        return Err(GapError::new(
            ErrorCode::ValidationError,
            format!(
                "`input.state` serialized size {} exceeds limit {MAX_STATE_BYTES} bytes (`GQL-025`)",
                state_jcs.len()
            ),
        ));
    }

    let raw_questions = input_obj
        .get("questions")
        .and_then(JsonValue::as_array)
        .ok_or_else(|| {
            GapError::new(
                ErrorCode::ValidationError,
                "`input.questions` must be a non-empty array (`GQL-025`)",
            )
        })?;
    if raw_questions.is_empty() || raw_questions.len() > MAX_QUESTIONS {
        return Err(GapError::new(
            ErrorCode::ValidationError,
            format!(
                "`input.questions` count {} out of allowed range 1..={MAX_QUESTIONS} (`GQL-025`)",
                raw_questions.len()
            ),
        ));
    }

    let mut seen_keys = BTreeSet::new();
    let mut questions = Vec::with_capacity(raw_questions.len());
    for (q_idx, q_val) in raw_questions.iter().enumerate() {
        let q_obj = q_val.as_object().ok_or_else(|| {
            GapError::new(
                ErrorCode::ValidationError,
                format!("`input.questions[{q_idx}]` must be an object"),
            )
        })?;
        let raw_key = q_obj
            .get("key")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| {
                GapError::new(
                    ErrorCode::ValidationError,
                    format!("`input.questions[{q_idx}].key` must be a string"),
                )
            })?;
        let key = gap_route::sanitize(raw_key, 128).trim().to_owned();
        if key.is_empty() || !seen_keys.insert(key.clone()) {
            return Err(GapError::new(
                ErrorCode::ValidationError,
                format!(
                    "`input.questions[{q_idx}].key` must be non-empty and unique (`GQL-025`)"
                ),
            ));
        }

        let kind = match q_obj.get("kind").and_then(JsonValue::as_str) {
            Some("CHOICE") => DecisionQuestionKind::Choice,
            Some("SCORE") => DecisionQuestionKind::Score,
            Some("NOUL") => DecisionQuestionKind::Noul,
            other => {
                return Err(GapError::new(
                    ErrorCode::ValidationError,
                    format!(
                        "invalid `input.questions[{q_idx}].kind` `{other:?}`; expected CHOICE, SCORE, or NOUL"
                    ),
                ));
            }
        };

        let raw_instr = q_obj
            .get("instructions")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| {
                GapError::new(
                    ErrorCode::ValidationError,
                    format!("`input.questions[{q_idx}].instructions` must be a string"),
                )
            })?;
        let instructions = gap_route::sanitize(raw_instr, 2048).trim().to_owned();
        if instructions.is_empty() {
            return Err(GapError::new(
                ErrorCode::ValidationError,
                format!("`input.questions[{q_idx}].instructions` must not be empty"),
            ));
        }

        let raw_criteria = match q_obj.get("criteria") {
            None | Some(JsonValue::Null) => Vec::new(),
            Some(JsonValue::Array(arr)) => arr.clone(),
            Some(_) => {
                return Err(GapError::new(
                    ErrorCode::ValidationError,
                    format!("`input.questions[{q_idx}].criteria` must be an array"),
                ));
            }
        };
        if raw_criteria.len() > MAX_CRITERIA {
            return Err(GapError::new(
                ErrorCode::ValidationError,
                format!(
                    "`input.questions[{q_idx}].criteria` length {} exceeds max {MAX_CRITERIA} (`GQL-025`)",
                    raw_criteria.len()
                ),
            ));
        }
        match kind {
            DecisionQuestionKind::Choice | DecisionQuestionKind::Score
                if raw_criteria.len() < 2 =>
            {
                return Err(GapError::new(
                    ErrorCode::ValidationError,
                    format!(
                        "`input.questions[{q_idx}].criteria` requires at least 2 options for {kind:?} (`GQL-025`)"
                    ),
                ));
            }
            DecisionQuestionKind::Noul
                if !raw_criteria.is_empty() && raw_criteria.len() != 2 =>
            {
                return Err(GapError::new(
                    ErrorCode::ValidationError,
                    format!(
                        "`input.questions[{q_idx}].criteria` for NOUL must be omitted/empty or contain exact 2 keys `true` and `false` (`GQL-025`, `RTE-047`)"
                    ),
                ));
            }
            _ => {}
        }

        let mut crit_keys = BTreeSet::new();
        let mut criteria = Vec::with_capacity(raw_criteria.len());
        for (c_idx, c_val) in raw_criteria.iter().enumerate() {
            let c_obj = c_val.as_object().ok_or_else(|| {
                GapError::new(
                    ErrorCode::ValidationError,
                    format!("`input.questions[{q_idx}].criteria[{c_idx}]` must be an object"),
                )
            })?;
            let c_key = c_obj
                .get("key")
                .and_then(JsonValue::as_str)
                .map(|s| gap_route::sanitize(s, 128).trim().to_owned())
                .filter(|s| !s.is_empty() && crit_keys.insert(s.clone()))
                .ok_or_else(|| {
                    GapError::new(
                        ErrorCode::ValidationError,
                        format!(
                            "`input.questions[{q_idx}].criteria[{c_idx}].key` must be non-empty and unique"
                        ),
                    )
                })?;
            let c_desc = c_obj
                .get("description")
                .and_then(JsonValue::as_str)
                .map(|s| gap_route::sanitize(s, 1024).trim().to_owned())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    GapError::new(
                        ErrorCode::ValidationError,
                        format!(
                            "`input.questions[{q_idx}].criteria[{c_idx}].description` must be non-empty"
                        ),
                    )
                })?;
            criteria.push(DecisionCriterionInput {
                key: c_key,
                description: c_desc,
            });
        }
        if kind == DecisionQuestionKind::Noul
            && !criteria.is_empty()
            && !(crit_keys.len() == 2
                && crit_keys.contains("true")
                && crit_keys.contains("false"))
        {
            return Err(GapError::new(
                ErrorCode::ValidationError,
                format!(
                    "`input.questions[{q_idx}].criteria` for NOUL must contain exact keys `true` and `false` (`GQL-025`, `RTE-047`)"
                ),
            ));
        }

        questions.push(DecisionQuestionInput {
            key,
            kind,
            instructions,
            criteria,
        });
    }

    let batch = engine
        .decide(
            ctx,
            DecideBatchRequest {
                state_jcs,
                questions,
            },
        )
        .await?;
    serde_json::to_value(batch).map_err(|err| {
        GapError::new(
            ErrorCode::Internal,
            format!("failed to serialize DecisionBatch response: {err}"),
        )
    })
}

fn sanitize_decide_json_value(val: &JsonValue) -> JsonValue {
    match val {
        JsonValue::String(s) => JsonValue::String(gap_route::sanitize(s, 4096)),
        JsonValue::Array(arr) => {
            JsonValue::Array(arr.iter().map(sanitize_decide_json_value).collect())
        }
        JsonValue::Object(obj) => JsonValue::Object(
            obj.iter()
                .map(|(k, v)| (gap_route::sanitize(k, 128), sanitize_decide_json_value(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Output from executing `Query.gap.pipeline` or `Mutation.gap.runPipeline` (`FLOW-001`).
pub(crate) struct BuiltinPipelineOutcome {
    pub data: JsonValue,
    pub errors: Vec<GapError>,
    pub receipt: Option<JsonValue>,
}

/// Bundled parameters for executing `Query.gap.pipeline` / `Mutation.gap.runPipeline`.
pub(crate) struct BuiltinPipelineRequest<'a> {
    pub engine: &'a OmniGapEngine,
    pub ctx: &'a RequestContext,
    pub caller_ctx: &'a OmniCallerCtx,
    pub validated: &'a ValidatedOperation,
    pub variables: &'a JsonMap<String, JsonValue>,
    pub req_extensions: &'a JsonMap<String, JsonValue>,
    pub is_outer_registered: bool,
    pub visibility: &'a OmniVisibility,
}

/// Executes `Query.gap.pipeline` or `Mutation.gap.runPipeline` via `gap_plan::plan_pipeline_operation`
/// + `gap_exec::pipeline::PipelineExecutor` (`FLOW-001`..`FLOW-012`).
pub(crate) async fn exec_gap_pipeline(
    req: BuiltinPipelineRequest<'_>,
) -> GapResult<BuiltinPipelineOutcome> {
    let engine = req.engine;
    let ctx = req.ctx;
    let caller_ctx = req.caller_ctx;
    let validated = req.validated;
    let variables = req.variables;
    let req_extensions = req.req_extensions;
    let is_outer_registered = req.is_outer_registered;
    let visibility = req.visibility;
    let plan_cfg = PlanConfig {
        limits: gap_core::config::LimitsConfig {
            max_cost_units: 100_000,
            ..Default::default()
        },
        ..PlanConfig::default()
    };

    let plan = Arc::new(plan_pipeline_operation(
        &ctx.snapshot,
        validated,
        &plan_cfg,
        OperationMode::Open,
        is_outer_registered,
        engine.persisted_ops().as_ref(),
        visibility,
    )?);

    let PlanNode::DataflowPipeline(ref pipe_box) = plan.root else {
        return Err(GapError::new(
            ErrorCode::Internal,
            "compiled pipeline plan root is not DataflowPipeline",
        ));
    };
    let pipeline_node = (**pipe_box).clone();

    let registry = engine.registry();
    let request_receipt = request_wants_execution_receipt(req_extensions);

    let mut deps = PipelineRuntimeDeps::new(registry);
    deps.clock = engine.clock();
    deps.policy = Some(engine.policy());
    deps.decision_logger = Some(engine.decision_log());
    deps.context_store = Some(Arc::clone(&engine.stores().context) as Arc<dyn ContextStore>);
    deps.idempotency = Some(Arc::clone(&engine.stores().idempotency) as Arc<dyn IdempotencyStore>);
    deps.audit = Some(Arc::clone(&engine.stores().audit) as Arc<dyn AuditLog>);
    deps.approval_gate = Some(Arc::clone(engine.approval_gate()));
    deps.auto_approve_policies = Some(engine.auto_approve_policy());
    deps.secret_redactor = engine.redactor();
    if request_receipt {
        deps.receipt_signing_key = Some(engine.stores().approval_signing_key.clone());
    }

    let auth_session_id = derive_session_context_id(ctx, caller_ctx);
    let effective_context_id = pipeline_node
        .context_id
        .clone()
        .unwrap_or_else(|| derive_fallback_context_id(&ctx.tenant, &ctx.principal.id, &auth_session_id));

    let is_agent_or_service = matches!(
        ctx.principal.kind,
        PrincipalKind::Agent | PrincipalKind::Service
    );
    if caller_ctx.taint_risk_score >= RULE_OF_TWO_HIGH_RISK_SCORE {
        if is_agent_or_service {
            let shared_risk = engine.session_risk();
            let key = SessionRiskKey {
                tenant: ctx.tenant.clone(),
                principal_id: ctx.principal.id.clone(),
                context_id: effective_context_id,
            };
            let _ = shared_risk.evaluate_and_update(
                &key,
                ActionRiskContribution {
                    ingests_untrusted: true,
                    accesses_sensitive: true,
                    side_effect: SideEffectLevel::None,
                },
                true,
            );
            deps.session_risk = Some(shared_risk);
        } else {
            // Request-local tainted tracker for tainted human requests so subsequent normal
            // Desktop UI clicks are never cross-contaminated.
            let isolated = Arc::new(SessionRiskTracker::with_clock(
                SessionRiskConfig::default(),
                engine.clock(),
            ));
            let key = SessionRiskKey {
                tenant: ctx.tenant.clone(),
                principal_id: ctx.principal.id.clone(),
                context_id: effective_context_id,
            };
            let _ = isolated.evaluate_and_update(
                &key,
                ActionRiskContribution {
                    ingests_untrusted: true,
                    accesses_sensitive: true,
                    side_effect: SideEffectLevel::None,
                },
                true,
            );
            deps.session_risk = Some(isolated);
        }
    } else if is_agent_or_service {
        deps.session_risk = Some(engine.session_risk());
    }

    let deadline = TokioInstant::now() + Duration::from_secs(30);
    let mut exec_ctx = PipelineExecContext::new(
        Arc::clone(&ctx.snapshot),
        Arc::clone(&plan),
        pipeline_node,
        ctx.principal.clone(),
        deadline,
    );
    exec_ctx.variables = variables.clone();
    exec_ctx.request_id = ctx.request_id.to_string();
    exec_ctx.auth_session_id = auth_session_id;
    exec_ctx.four_eyes = false;
    exec_ctx.allow_per_key_fallback = true;
    exec_ctx.request_receipt = request_receipt;
    exec_ctx.sync_read_receipts = request_receipt;
    exec_ctx.tenant_salt = tenant_receipt_salt(engine);
    exec_ctx.issuer = OMNI_RECEIPT_ISSUER.to_owned();
    exec_ctx.verification_method = OMNI_RECEIPT_VERIFICATION_METHOD.to_owned();
    exec_ctx.limits = ExecLimits::default();

    if let Some(proof) = parse_approval_proof_from_extensions(req_extensions) {
        if let Some(gap_ext) = req_extensions.get("gap").and_then(JsonValue::as_object) {
            if let Some(key) = gap_ext
                .get("approvalProofKey")
                .and_then(JsonValue::as_str)
            {
                exec_ctx.approval_proofs.insert(key.to_owned(), proof.clone());
            }
        }
        exec_ctx
            .approval_proofs
            .insert("*".to_owned(), proof.clone());
        exec_ctx
            .approval_proofs
            .entry(proof.approval_id.clone())
            .or_insert(proof);
    }

    let executor = PipelineExecutor::new(deps);
    let exec_res = executor.execute(&exec_ctx).await;
    if validated
        .operation()
        .is_some_and(|op| op.operation_type == OperationType::Mutation)
        && (!exec_res.completed_mutations.is_empty()
            || exec_res
                .steps
                .iter()
                .any(|s| s.status == PipelineStepStatus::Completed))
    {
        for prov in &exec_res.step_provenance {
            if let Ok(bid) = gap_core::ids::BranchId::new(&prov.branch) {
                engine.invalidate_response_cache_branch(&bid);
            }
        }
    }
    Ok(format_pipeline_result(exec_res))
}

fn format_pipeline_result(res: PipelineExecResult) -> BuiltinPipelineOutcome {
    let steps_json: Vec<JsonValue> = res
        .steps
        .into_iter()
        .map(|s| {
            let status_str = match s.status {
                PipelineStepStatus::Completed => "COMPLETED",
                PipelineStepStatus::Skipped => "SKIPPED",
                PipelineStepStatus::Failed => "FAILED",
                PipelineStepStatus::Canceled => "CANCELED",
                PipelineStepStatus::InputRequired => "INPUT_REQUIRED",
            };
            let errs_json: Vec<JsonValue> = s
                .errors
                .into_iter()
                .map(|e| {
                    let retryable = e
                        .extensions
                        .retry
                        .as_ref()
                        .map_or_else(|| e.extensions.code.default_retryable(), |r| r.retryable);
                    json!({
                        "code": e.extensions.code.as_str(),
                        "message": e.message,
                        "retryable": retryable,
                    })
                })
                .collect();
            json!({
                "id": s.id,
                "status": status_str,
                "data": s.data.unwrap_or(JsonValue::Null),
                "errors": errs_json,
            })
        })
        .collect();

    let pending_approval = res.pending_approval.map(|pa| {
        json!({
            "id": pa.id,
            "action": pa.action,
            "summary": pa.summary,
            "sideEffect": pa.side_effect,
            "expiresAt": pa.expires_at.to_string(),
        })
    });

    let data = json!({
        "taskId": res.task_id,
        "state": task_status_graphql_str(res.state),
        "steps": steps_json,
        "partial": res.partial,
        "pendingApproval": pending_approval,
    });

    let errors: Vec<GapError> = res
        .errors
        .into_iter()
        .map(|e| GapError::new(e.extensions.code, e.message))
        .collect();

    BuiltinPipelineOutcome {
        data,
        errors,
        receipt: res.receipt,
    }
}

/// Real GraphQL `Subscription` stream routed through `ConnectorRegistry::open_subscribe` (`GQLX-009`).
pub(crate) fn exec_subscription_stream<'a>(
    engine: &'a OmniGapEngine,
    ctx: &'a RequestContext,
    caller_ctx: OmniCallerCtx,
    validated: ValidatedOperation,
    variables: JsonMap<String, JsonValue>,
    authz_ctx: AuthzContext,
) -> Pin<Box<dyn Stream<Item = GraphqlResponse> + Send + 'a>> {
    let generation = ctx.snapshot.generation;
    Box::pin(
        stream::once(async move {
        let Some(op) = validated.operation() else {
            return Box::pin(stream::once(async move {
                error_graphql_response(
                    generation,
                    GapError::new(ErrorCode::ValidationError, "missing subscription operation"),
                )
            })) as Pin<Box<dyn Stream<Item = GraphqlResponse> + Send + 'a>>;
        };

        let mut fields = Vec::new();
        let mut visiting = BTreeSet::new();
        if let Err(err) = collect_exec_fields(
            &validated.document,
            &op.selection_set.selections,
            &mut visiting,
            &mut fields,
        ) {
            return Box::pin(stream::once(async move {
                error_graphql_response(generation, err)
            }));
        }
        if fields.len() != 1 {
            return Box::pin(stream::once(async move {
                error_graphql_response(
                    generation,
                    GapError::new(
                        ErrorCode::ValidationError,
                        "GraphQL subscriptions must select exactly one root subscription field",
                    ),
                )
            }));
        }

        let field = fields[0];
        let field_name = field.name.as_str().to_owned();
        let response_key = field.alias.as_ref().unwrap_or(&field.name).as_str().to_owned();

        let coord = FieldCoordinate::new("Subscription", &field_name);
        let Some(branch_uid) = ctx.snapshot.ownership.owner(&coord) else {
            return Box::pin(stream::once(async move {
                error_graphql_response(
                    generation,
                    GapError::new(
                        ErrorCode::UnknownField,
                        format!("subscription field `Subscription.{field_name}` has no owning branch"),
                    ),
                )
            }));
        };
        let Some(branch_desc) = ctx.snapshot.branches.get(&branch_uid) else {
            return Box::pin(stream::once(async move {
                error_graphql_response(
                    generation,
                    GapError::new(
                        ErrorCode::BranchError,
                        format!("owning branch `{branch_uid}` not present in snapshot"),
                    ),
                )
            }));
        };

        let op_desc = branch_desc
            .operations
            .iter()
            .find(|o| o.kind == OpKind::Subscription && o.id.name() == field_name);
        let qualified_op = op_desc.map_or_else(
            || format!("{}.{field_name}", branch_desc.id.as_str()),
            |o| o.id.as_str().to_owned(),
        );
        let return_type = ctx
            .snapshot
            .schema
            .types
            .get("Subscription")
            .and_then(|ext| match ext {
                ExtendedType::Object(obj) => obj
                    .fields
                    .get(field_name.as_str())
                    .map(|fd| fd.ty.inner_named_type().as_str().to_owned()),
                _ => None,
            });

        let mut res = ResourceAttributes::operation(
            &qualified_op,
            omni_tenant_id(),
            branch_desc.id.as_str(),
            branch_desc.trust,
            SideEffectLevel::None,
        );
        res.status = branch_desc.status;
        res.classification = classification_for_operation(&qualified_op, &field_name).to_owned();
        if let Some(od) = op_desc {
            res.group = od.group.as_str().to_owned();
        }

        let authorizer: Arc<dyn SubscriptionEventAuthorizer> = Arc::new(OmniSubscriptionAuthorizer {
            policy: engine.policy(),
            principal: ctx.principal.clone(),
            resource: res,
            authz_context: authz_ctx,
        });
        if let Err(err) = authorizer.authorize_event() {
            return Box::pin(stream::once(async move {
                error_graphql_response(generation, err)
            }));
        }

        let args_map = match resolve_field_arguments_json(field, &variables) {
            Ok(m) => m,
            Err(err) => {
                return Box::pin(stream::once(async move {
                    error_graphql_response(generation, err)
                }));
            }
        };
        let mut proto_args = args_map;
        if let Ok(meta) = serde_json::to_value(json!({
            "permission": caller_ctx.permission,
            "is_guest": caller_ctx.is_guest,
            "paired_device_id": caller_ctx.paired_device_id,
            "client_ip": caller_ctx.client_ip.to_string(),
            "is_desktop_ipc": caller_ctx.is_desktop_ipc,
        })) {
            if let Some(meta_obj) = meta.as_object() {
                proto_args.insert(
                    "_caller_permission".to_owned(),
                    JsonValue::String(caller_ctx.permission.clone()),
                );
                proto_args.insert("_is_guest".to_owned(), JsonValue::Bool(caller_ctx.is_guest));
                proto_args.insert(
                    "_client_ip".to_owned(),
                    JsonValue::String(caller_ctx.client_ip.to_string()),
                );
                proto_args.insert(
                    "_is_desktop_ipc".to_owned(),
                    JsonValue::Bool(caller_ctx.is_desktop_ipc),
                );
                if let Some(ref pdev) = caller_ctx.paired_device_id {
                    proto_args.insert("_paired_device_id".to_owned(), JsonValue::String(pdev.clone()));
                }
                proto_args.insert("_caller_meta".to_owned(), JsonValue::Object(meta_obj.clone()));
            }
        }
        let arguments = Some(json_map_to_prost_struct(&proto_args));
        let selection = selection_set_to_proto(&validated.document, &field.selection_set);

        let spec = BranchSubscriptionSpec {
            branch_uid,
            operation: field_name,
            response_key,
            return_type,
            arguments,
            selection,
            has_pii_scope: ctx.principal.scopes.contains("pii:read")
                || ctx.principal.scopes.contains("host:desktop"),
            resume_token: String::new(),
            snapshot_generation: generation,
            request_id: ctx.request_id.to_string(),
        };

        let mut scope = CallScope::for_test(TokioInstant::now() + Duration::from_secs(3600));
        scope.request_id = ctx.request_id.to_string();
        scope.tenant_id = ctx.tenant.as_str().to_owned();
        let registry = engine.registry();
        let handle = match start_branch_subscription(
            &registry,
            Arc::clone(&ctx.snapshot),
            spec,
            scope,
            authorizer,
            engine.redactor(),
        )
        .await
        {
            Ok(h) => h,
            Err(err) => {
                return Box::pin(stream::once(async move {
                    error_graphql_response(generation, err)
                }));
            }
        };

        let (rx, cancel) = handle.into_parts();
        let drop_guard = Arc::new(cancel.drop_guard());
        Box::pin(stream::unfold(
            (rx, drop_guard),
            move |(mut rx, guard)| async move {
                let item = rx.recv().await?;
                let resp = match item {
                    BranchSubscriptionItem::Next(envelope) => {
                        let data = envelope.get("data").cloned();
                        let extensions = envelope
                            .get("extensions")
                            .and_then(JsonValue::as_object)
                            .cloned()
                            .unwrap_or_default();
                        GraphqlResponse {
                            data,
                            errors: Vec::new(),
                            extensions,
                        }
                    }
                    BranchSubscriptionItem::Error(gql_err) => {
                        error_graphql_response(
                            generation,
                            GapError::new(gql_err.extensions.code, gql_err.message),
                        )
                    }
                };
                Some((resp, (rx, guard)))
            },
        )) as Pin<Box<dyn Stream<Item = GraphqlResponse> + Send + 'a>>
    })
    .flatten(),
    )
}

struct OmniSubscriptionAuthorizer {
    policy: Arc<CompiledPolicySet>,
    principal: Principal,
    resource: ResourceAttributes,
    authz_context: AuthzContext,
}

impl SubscriptionEventAuthorizer for OmniSubscriptionAuthorizer {
    fn authorize_event(&self) -> Result<(), GapError> {
        let discover = self.policy.evaluate_single(
            &self.principal,
            AuthzAction::Discover,
            &self.resource,
            &self.authz_context,
        );
        let execute = self.policy.evaluate_single(
            &self.principal,
            AuthzAction::Execute,
            &self.resource,
            &self.authz_context,
        );
        if discover.decision == DecisionKind::Allow && execute.decision == DecisionKind::Allow {
            Ok(())
        } else {
            Err(GapError::new(
                ErrorCode::Forbidden,
                "access denied for subscription stream",
            ))
        }
    }
}

fn selection_set_to_proto(
    document: &Valid<ExecutableDocument>,
    sel_set: &SelectionSet,
) -> Option<ProtoSelection> {
    let mut visited = BTreeSet::new();
    let fields = selection_set_fields_to_proto(document, sel_set, &mut visited);
    (!fields.is_empty()).then_some(ProtoSelection { fields })
}

fn selection_set_fields_to_proto<'a>(
    document: &'a Valid<ExecutableDocument>,
    sel_set: &'a SelectionSet,
    visited: &mut BTreeSet<&'a str>,
) -> Vec<ProtoSelectionField> {
    let mut out = Vec::new();
    for sel in &sel_set.selections {
        match sel {
            Selection::Field(field) => {
                let children = selection_set_to_proto(document, &field.selection_set);
                out.push(ProtoSelectionField {
                    name: field.name.as_str().to_owned(),
                    alias: field
                        .alias
                        .as_ref()
                        .map_or_else(String::new, |a| a.as_str().to_owned()),
                    args: None,
                    children,
                });
            }
            Selection::InlineFragment(inline) => {
                out.extend(selection_set_fields_to_proto(
                    document,
                    &inline.selection_set,
                    visited,
                ));
            }
            Selection::FragmentSpread(spread) => {
                let fname = spread.fragment_name.as_str();
                if visited.insert(fname) {
                    if let Some(frag) = document.fragments.get(&spread.fragment_name) {
                        out.extend(selection_set_fields_to_proto(
                            document,
                            &frag.selection_set,
                            visited,
                        ));
                    }
                    visited.remove(fname);
                }
            }
        }
    }
    out
}

/// Real [`DelegatedStepClient`] for `TaskEngine` (`RUN-082`, `RUN-083`, `RUN-084`).
///
/// Routes:
/// - `"media"` -> `media` connector's native `start_task` / `get_task` / `cancel_task` RPCs
/// - `"librarian"` / `"omni-music"` -> `crate::agent::agent_chat_with_gap` tracked durably in `tasks.db`
pub(crate) struct OmniDelegatedStepClient {
    engine: Weak<OmniGapEngineInner>,
    librarian_aborts: Mutex<BTreeMap<String, AbortHandle>>,
}

impl OmniDelegatedStepClient {
    #[must_use]
    pub fn new(engine: Weak<OmniGapEngineInner>) -> Self {
        Self {
            engine,
            librarian_aborts: Mutex::new(BTreeMap::new()),
        }
    }

    fn upgrade_engine(&self) -> GapResult<OmniGapEngine> {
        self.engine
            .upgrade()
            .map(OmniGapEngine::from_inner)
            .ok_or_else(|| {
                GapError::new(
                    ErrorCode::Internal,
                    "OmniGapEngine dropped before delegated step execution",
                )
            })
    }

    fn map_proto_status_to_delegate(status: ProtoTaskStatus) -> DelegateStartResult {
        let state = match ProtoTaskState::try_from(status.state)
            .unwrap_or(ProtoTaskState::Working)
        {
            ProtoTaskState::Submitted => TaskStatus::Submitted,
            ProtoTaskState::Working => TaskStatus::Working,
            ProtoTaskState::InputRequired => TaskStatus::InputRequired,
            ProtoTaskState::AuthRequired => TaskStatus::AuthRequired,
            ProtoTaskState::Completed => TaskStatus::Completed,
            ProtoTaskState::Failed => TaskStatus::Failed,
            ProtoTaskState::Canceled => TaskStatus::Canceled,
            ProtoTaskState::Rejected => TaskStatus::Rejected,
            ProtoTaskState::Unspecified => TaskStatus::Working,
        };
        let artifacts: Vec<TaskArtifactView> = status
            .artifacts
            .into_iter()
            .map(|a| TaskArtifactView {
                id: a.id,
                name: (!a.name.is_empty()).then_some(a.name),
                media_type: a.media_type,
                data: a
                    .data
                    .as_ref()
                    .map(|s| JsonValue::Object(prost_struct_to_json_map(s))),
                uri: (!a.uri.is_empty()).then_some(a.uri),
                sha256: (!a.sha256.is_empty()).then_some(a.sha256),
            })
            .collect();
        let error = status.error.map(|e| TaskErrorView {
            code: format!("{:?}", e.code),
            message: e.message,
            retryable: e.retryable,
            reason: None,
        });
        let result = if state == TaskStatus::Completed {
            artifacts
                .first()
                .and_then(|a| a.data.clone())
                .or_else(|| {
                    (!status.message.is_empty()).then(|| json!({ "message": status.message }))
                })
        } else {
            None
        };
        DelegateStartResult {
            remote_task_id: status.task_id,
            status: state,
            result,
            error,
            artifacts,
        }
    }

    fn make_scope(ctx: &RequestContext, cancel: CancellationToken) -> CallScope {
        let mut scope = CallScope::for_test(TokioInstant::now() + Duration::from_secs(300));
        scope.cancel = cancel;
        scope.request_id = ctx.request_id.to_string();
        scope.tenant_id = ctx.tenant.as_str().to_owned();
        scope
    }

    async fn start_librarian_task(
        &self,
        engine: OmniGapEngine,
        ctx: &RequestContext,
        operation: &str,
        context_id: Option<&str>,
        message: &JsonValue,
        cancel: CancellationToken,
    ) -> GapResult<DelegateStartResult> {
        let task_id = TaskId::new_v7();
        let remote_id = task_id.to_string();
        let now = engine.clock().now_timestamp();
        let msg_obj = message.as_object();
        let prompt = msg_obj
            .and_then(|m| {
                m.get("prompt")
                    .or_else(|| m.get("message"))
                    .or_else(|| m.get("query"))
                    .and_then(JsonValue::as_str)
            })
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| message.to_string());

        let caller = crate::gap_gateway::caller_ctx::caller_ctx_from_request(ctx);
        let session_id = msg_obj
            .and_then(|m| {
                m.get("sessionId")
                    .or_else(|| m.get("session_id"))
                    .and_then(JsonValue::as_str)
            })
            .map(str::to_owned)
            .or_else(|| context_id.map(str::to_owned))
            .unwrap_or_else(|| format!("delegated-{}", remote_id));

        let payload_json = json!({
            "kind": DELEGATED_LIBRARIAN_KIND,
            "operation": operation,
            "sessionId": session_id,
            "prompt": prompt,
        })
        .to_string();

        let rec = TaskRecord {
            task_id,
            status: TaskStatus::Working,
            payload_json: payload_json.clone(),
            lease_owner: Some("delegated-librarian".to_owned()),
            lease_expires_at: None,
            updated_at: now,
        };
        let ev = TaskEventRecord {
            task_id,
            seq: 1,
            status: TaskStatus::Working,
            payload_json,
            emitted_at: now,
        };
        engine
            .stores()
            .tasks
            .put_task(&ctx.tenant_scope(), &rec, &ev)
            .map_err(|e| e.into_gap_error("create-delegated-librarian-task"))?;

        if let Some(handles) = engine.runtime_handles() {
            let input = AgentChatInput {
                prompt: prompt.clone(),
                session_id: session_id.clone(),
                agent_model: msg_obj
                    .and_then(|m| m.get("agentModel").or_else(|| m.get("agent_model")).and_then(JsonValue::as_str))
                    .unwrap_or_default()
                    .to_owned(),
                api_base_url: msg_obj
                    .and_then(|m| m.get("apiBaseUrl").or_else(|| m.get("api_base_url")).and_then(JsonValue::as_str))
                    .unwrap_or_default()
                    .to_owned(),
                api_key: msg_obj
                    .and_then(|m| m.get("apiKey").or_else(|| m.get("api_key")).and_then(JsonValue::as_str))
                    .unwrap_or_default()
                    .to_owned(),
                context_json: msg_obj
                    .and_then(|m| m.get("contextJson").or_else(|| m.get("context_json")).and_then(JsonValue::as_str))
                    .map(str::to_owned),
                device_id: caller.paired_device_id.clone(),
                target_device_id: msg_obj
                    .and_then(|m| {
                        m.get("targetDeviceId")
                            .or_else(|| m.get("target_device_id"))
                            .and_then(JsonValue::as_str)
                    })
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                caller: caller.clone(),
                clarification_auto: false,
            };
            let engine_arc = Arc::new(engine.clone());
            let tenant = ctx.tenant_scope();
            let op_owned = operation.to_owned();
            let remote_id_task = remote_id.clone();

            let jh = tokio::spawn(async move {
                let res = tokio::select! {
                    biased;
                    () = cancel.cancelled() => Err("delegated librarian task canceled".to_owned()),
                    r = crate::agent::agent_chat_with_gap(handles, Arc::clone(&engine_arc), input, None) => r,
                };
                let (next_status, next_payload, event_msg) = if cancel.is_cancelled() {
                    (
                        TaskStatus::Canceled,
                        json!({
                            "kind": DELEGATED_LIBRARIAN_KIND,
                            "operation": op_owned,
                            "sessionId": session_id,
                        })
                        .to_string(),
                        "Canceled".to_owned(),
                    )
                } else {
                    match res {
                        Ok(reply) => (
                            TaskStatus::Completed,
                            json!({
                                "kind": DELEGATED_LIBRARIAN_KIND,
                                "operation": op_owned,
                                "sessionId": session_id,
                                "reply": reply,
                            })
                            .to_string(),
                            "Completed".to_owned(),
                        ),
                        Err(err_msg) => (
                            TaskStatus::Failed,
                            json!({
                                "kind": DELEGATED_LIBRARIAN_KIND,
                                "operation": op_owned,
                                "sessionId": session_id,
                                "error": err_msg,
                            })
                            .to_string(),
                            err_msg,
                        ),
                    }
                };

                let ts = engine_arc.clock().now_timestamp();
                let _ = engine_arc.stores().tasks.transition_task(
                    &tenant,
                    &TaskTransitionRequest {
                        task_id,
                        to_status: next_status,
                        payload_json: Some(next_payload),
                        lease_owner: Some(None),
                        lease_expires_at: Some(None),
                        event_payload_json: json!({
                            "id": remote_id_task,
                            "message": event_msg,
                        })
                        .to_string(),
                        now: ts,
                    },
                );
            });
            if let Ok(mut guard) = self.librarian_aborts.lock() {
                guard.insert(remote_id.clone(), jh.abort_handle());
            }
            Ok(DelegateStartResult {
                remote_task_id: remote_id,
                status: TaskStatus::Working,
                result: None,
                error: None,
                artifacts: Vec::new(),
            })
        } else {
            // Standalone unit-test fallback without `OmniRuntimeHandles`: delegate via `librarian` MutationTarget.
            let mutator = engine.mutator_for_branch("librarian")?;
            let mut call_ctx = build_call_context(ctx);
            call_ctx.idempotency_key = format!("del-lib-{remote_id}");
            let mut args_map = msg_obj.cloned().unwrap_or_default();
            args_map
                .entry("prompt".to_owned())
                .or_insert_with(|| JsonValue::String(prompt));
            args_map
                .entry("sessionId".to_owned())
                .or_insert_with(|| JsonValue::String(session_id.clone()));
            let req = MutateRequest {
                ctx: Some(call_ctx),
                operation: if operation.is_empty() || operation == "delegate" {
                    "agentChat".to_owned()
                } else {
                    operation.to_owned()
                },
                arguments: Some(json_map_to_prost_struct(&args_map)),
                selection: None,
                dry_run: false,
                approval: None,
            };
            let scope = Self::make_scope(ctx, cancel);
            let mut_res = mutator.mutate(req, scope).await;
            let now2 = engine.clock().now_timestamp();
            match mut_res {
                Ok(resp) => {
                    let result_val = resp
                        .result
                        .as_ref()
                        .map(|s| JsonValue::Object(prost_struct_to_json_map(s)))
                        .unwrap_or_else(|| json!({}));
                    let next_payload = json!({
                        "kind": DELEGATED_LIBRARIAN_KIND,
                        "operation": operation,
                        "sessionId": session_id,
                        "result": result_val,
                    })
                    .to_string();
                    let _ = engine.stores().tasks.transition_task(
                        &ctx.tenant_scope(),
                        &TaskTransitionRequest {
                            task_id,
                            to_status: TaskStatus::Completed,
                            payload_json: Some(next_payload),
                            lease_owner: Some(None),
                            lease_expires_at: Some(None),
                            event_payload_json: "{}".to_owned(),
                            now: now2,
                        },
                    );
                    Ok(DelegateStartResult {
                        remote_task_id: remote_id,
                        status: TaskStatus::Completed,
                        result: Some(result_val),
                        error: None,
                        artifacts: Vec::new(),
                    })
                }
                Err(ngc_err) => {
                    let err_msg = ngc_err.message().to_owned();
                    let next_payload = json!({
                        "kind": DELEGATED_LIBRARIAN_KIND,
                        "operation": operation,
                        "sessionId": session_id,
                        "error": err_msg,
                    })
                    .to_string();
                    let _ = engine.stores().tasks.transition_task(
                        &ctx.tenant_scope(),
                        &TaskTransitionRequest {
                            task_id,
                            to_status: TaskStatus::Failed,
                            payload_json: Some(next_payload),
                            lease_owner: Some(None),
                            lease_expires_at: Some(None),
                            event_payload_json: "{}".to_owned(),
                            now: now2,
                        },
                    );
                    Ok(DelegateStartResult {
                        remote_task_id: remote_id,
                        status: TaskStatus::Failed,
                        result: None,
                        error: Some(TaskErrorView {
                            code: format!("{:?}", ngc_err.code),
                            message: err_msg,
                            retryable: ngc_err.retryable,
                            reason: None,
                        }),
                        artifacts: Vec::new(),
                    })
                }
            }
        }
    }
}

impl DelegatedStepClient for OmniDelegatedStepClient {
    fn start_task<'a>(
        &'a self,
        ctx: &'a RequestContext,
        branch: &'a str,
        operation: &'a str,
        context_id: Option<&'a str>,
        message: &'a JsonValue,
        expect_artifacts: &'a [String],
        cancel: CancellationToken,
    ) -> TaskFuture<'a, DelegateStartResult> {
        Box::pin(async move {
            let engine = self.upgrade_engine()?;
            match branch {
                "media" => {
                    let target = engine.task_target_for_branch("media")?;
                    let msg_map = message.as_object().cloned().unwrap_or_default();
                    let op_name = if operation.trim().is_empty() || operation == "delegate" {
                        "downloadYoutube".to_owned()
                    } else {
                        operation.to_owned()
                    };
                    let req = StartTaskRequest {
                        ctx: Some(build_call_context(ctx)),
                        context_id: context_id.unwrap_or_default().to_owned(),
                        operation: op_name,
                        message: Some(json_map_to_prost_struct(&msg_map)),
                        expect_artifacts: expect_artifacts.to_vec(),
                    };
                    let scope = Self::make_scope(ctx, cancel);
                    let proto_status = target.start_task(req, scope).await.map_err(|e| {
                        GapError::new(ErrorCode::BranchError, e.message())
                    })?;
                    Ok(Self::map_proto_status_to_delegate(proto_status))
                }
                "librarian" | "omni-music" => {
                    self.start_librarian_task(engine, ctx, operation, context_id, message, cancel)
                        .await
                }
                other => Err(GapError::new(
                    ErrorCode::UnsupportedFeature,
                    format!("delegation to branch `{other}` is not supported"),
                )),
            }
        })
    }

    fn get_remote_task<'a>(
        &'a self,
        ctx: &'a RequestContext,
        branch: &'a str,
        remote_task_id: &'a str,
    ) -> TaskFuture<'a, DelegateStartResult> {
        Box::pin(async move {
            let engine = self.upgrade_engine()?;
            match branch {
                "media" => {
                    let target = engine.task_target_for_branch("media")?;
                    let req = GetTaskRequest {
                        ctx: Some(build_call_context(ctx)),
                        task_id: remote_task_id.to_owned(),
                    };
                    let scope = Self::make_scope(ctx, CancellationToken::new());
                    let proto_status = target.get_task(req, scope).await.map_err(|e| {
                        GapError::new(ErrorCode::TaskNotFound, e.message())
                    })?;
                    Ok(Self::map_proto_status_to_delegate(proto_status))
                }
                "librarian" | "omni-music" => {
                    let task_id = remote_task_id.parse::<TaskId>().map_err(|_| {
                        GapError::new(
                            ErrorCode::TaskNotFound,
                            format!("invalid delegated task id `{remote_task_id}`"),
                        )
                    })?;
                    let rec = engine
                        .stores()
                        .tasks
                        .get_task(&ctx.tenant_scope(), task_id)
                        .map_err(|e| e.into_gap_error("get-delegated-librarian-task"))?
                        .ok_or_else(|| {
                            GapError::new(
                                ErrorCode::TaskNotFound,
                                format!("delegated task `{remote_task_id}` not found"),
                            )
                        })?;
                    let payload: JsonValue =
                        serde_json::from_str(&rec.payload_json).unwrap_or(JsonValue::Null);
                    let result = if rec.status == TaskStatus::Completed {
                        payload
                            .get("result")
                            .cloned()
                            .or_else(|| payload.get("reply").map(|r| json!({ "reply": r })))
                    } else {
                        None
                    };
                    let error = if rec.status == TaskStatus::Failed {
                        Some(TaskErrorView {
                            code: ErrorCode::BranchError.as_str().to_owned(),
                            message: payload
                                .get("error")
                                .and_then(JsonValue::as_str)
                                .unwrap_or("delegated librarian task failed")
                                .to_owned(),
                            retryable: false,
                            reason: None,
                        })
                    } else {
                        None
                    };
                    Ok(DelegateStartResult {
                        remote_task_id: remote_task_id.to_owned(),
                        status: rec.status,
                        result,
                        error,
                        artifacts: Vec::new(),
                    })
                }
                other => Err(GapError::new(
                    ErrorCode::UnsupportedFeature,
                    format!("delegation poll on branch `{other}` is not supported"),
                )),
            }
        })
    }

    fn cancel_remote_task<'a>(
        &'a self,
        ctx: &'a RequestContext,
        branch: &'a str,
        remote_task_id: &'a str,
        reason: Option<&'a str>,
    ) -> TaskFuture<'a, TaskStatus> {
        Box::pin(async move {
            let engine = self.upgrade_engine()?;
            match branch {
                "media" => {
                    let target = engine.task_target_for_branch("media")?;
                    let req = CancelTaskRequest {
                        ctx: Some(build_call_context(ctx)),
                        task_id: remote_task_id.to_owned(),
                        reason: reason.unwrap_or("Canceled").to_owned(),
                    };
                    let scope = Self::make_scope(ctx, CancellationToken::new());
                    let proto_status = target.cancel_task(req, scope).await.map_err(|e| {
                        GapError::new(ErrorCode::TaskNotFound, e.message())
                    })?;
                    Ok(Self::map_proto_status_to_delegate(proto_status).status)
                }
                "librarian" | "omni-music" => {
                    if let Ok(mut guard) = self.librarian_aborts.lock() {
                        if let Some(abort) = guard.remove(remote_task_id) {
                            abort.abort();
                        }
                    }
                    let task_id = remote_task_id.parse::<TaskId>().map_err(|_| {
                        GapError::new(
                            ErrorCode::TaskNotFound,
                            format!("invalid delegated task id `{remote_task_id}`"),
                        )
                    })?;
                    let tenant = ctx.tenant_scope();
                    if let Some(rec) = engine
                        .stores()
                        .tasks
                        .get_task(&tenant, task_id)
                        .map_err(|e| e.into_gap_error("get-delegated-before-cancel"))?
                    {
                        if !rec.status.is_terminal() {
                            let now = engine.clock().now_timestamp();
                            let _ = engine.stores().tasks.transition_task(
                                &tenant,
                                &TaskTransitionRequest {
                                    task_id,
                                    to_status: TaskStatus::Canceled,
                                    payload_json: None,
                                    lease_owner: Some(None),
                                    lease_expires_at: Some(None),
                                    event_payload_json: json!({
                                        "reason": reason.unwrap_or("Canceled"),
                                    })
                                    .to_string(),
                                    now,
                                },
                            );
                        }
                    }
                    Ok(TaskStatus::Canceled)
                }
                other => Err(GapError::new(
                    ErrorCode::UnsupportedFeature,
                    format!("delegation cancel on branch `{other}` is not supported"),
                )),
            }
        })
    }
}

/// Checks whether a `tasks.db` payload is an A2A or internal delegated record rather than a GAP task.
pub(crate) fn is_non_gap_task_payload(payload_json: &str) -> bool {
    if let Ok(val) = serde_json::from_str::<JsonValue>(payload_json) {
        matches!(
            val.get("kind").and_then(JsonValue::as_str),
            Some("a2a_task" | DELEGATED_LIBRARIAN_KIND)
        )
    } else {
        false
    }
}

#[cfg(test)]
mod track2_tests {
    use std::collections::BTreeMap;
    use std::net::{IpAddr, Ipv4Addr};
    use std::sync::Arc;
    use std::time::Duration;

    use axum::body::{to_bytes, Body};
    use axum::http::{Method, Request, StatusCode};
    use axum::routing::post;
    use axum::{Json, Router};
    use gap_a2a::inbound::{A2aTaskBackend, InboundSendRequest};
    use gap_a2a::wire::{A2aMessage, A2aPart, A2aRole, TraceExtension};
    use gap_core::clock::SystemClock;
    use gap_core::context::{Principal, PrincipalKind};
    use gap_core::ids::TenantId;
    use gap_core::secret::SecretString;
    use gap_core::snapshot::{SideEffectLevel, TrustTier};
    use gap_core::traits::{GraphqlEngine, GraphqlRequest};
    use gap_sec::authz::{
        AuthzAction, AuthzContext, CompiledPolicySet, DecisionKind, ResourceAttributes,
    };
    use gap_sec::json::JsonValue as GapJsonValue;
    use serde_json::{json, Value as JsonValue};
    use std::sync::Mutex;
    use tempfile::TempDir;
    use tokio::net::TcpListener;

    use crate::gap_gateway::a2a_backend::OmniA2aTaskBackend;
    use crate::gap_gateway::caller_ctx::{omni_tenant_id, OmniCallerCtx};
    use crate::gap_gateway::engine::OmniGapEngine;
    use crate::gap_gateway::http::{
        handle_graphql_http, handle_graphql_stream_http, resolve_agui_chat_caller,
        GapHttpGateway,
    };
    use crate::gap_gateway::s1_transport::{
        OmniS1Backend, OmniS1BackendSpec, SystemOneProviderKind,
    };
    use crate::gap_gateway::stores::OmniGapStores;
    use crate::gap_gateway::visibility::{omni_cedar_schema, OMNI_CEDAR_POLICIES};

    fn loopback() -> IpAddr {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    }

    #[test]
    fn track2_cedar_decide_permissions_allow_and_deny_guest() {
        let policy = CompiledPolicySet::compile(&omni_cedar_schema(), &[OMNI_CEDAR_POLICIES])
            .expect("compile OMNI_CEDAR_POLICIES");
        let res = ResourceAttributes::operation(
            "gap.decide",
            omni_tenant_id(),
            "gap",
            TrustTier::T0,
            SideEffectLevel::None,
        );
        let authz_ctx = AuthzContext::minimal(omni_tenant_id());

        let desktop = OmniCallerCtx::desktop(loopback()).to_principal();
        let admin_web = OmniCallerCtx::admin_web(loopback()).to_principal();
        let paired_read = OmniCallerCtx::paired("dev-1", "read", loopback()).to_principal();
        let mut service_peer = Principal::new(
            "peer-node-1".to_owned(),
            PrincipalKind::Service,
            TenantId::new(omni_tenant_id().as_str()).expect("tenant"),
        );
        service_peer.scopes.insert("read".to_owned());
        let guest = OmniCallerCtx::guest(loopback()).to_principal();

        for (label, principal) in [
            ("desktop", &desktop),
            ("admin_web", &admin_web),
            ("paired_read", &paired_read),
            ("service_peer", &service_peer),
        ] {
            let eval = policy.evaluate_single(principal, AuthzAction::Discover, &res, &authz_ctx);
            assert_eq!(
                eval.decision,
                DecisionKind::Allow,
                "{label} should be permitted Action::Discover on gap.decide"
            );
        }

        let guest_eval = policy.evaluate_single(&guest, AuthzAction::Discover, &res, &authz_ctx);
        assert_eq!(
            guest_eval.decision,
            DecisionKind::Deny,
            "guest should be denied Action::Discover on gap.decide by Rule 13"
        );
    }

    #[tokio::test]
    async fn track2_embedded_gateway_registers_seven_branches_without_warnings() {
        std::env::set_var("OMNI_DISABLE_KEYCHAIN", "1");
        let dir = TempDir::new().expect("tempdir");
        let handles =
            crate::connectors::OmniRuntimeHandles::for_test(dir.path()).expect("handles");
        let stores = OmniGapStores::open_default(dir.path().join("gap")).expect("stores");
        let engine = OmniGapEngine::build_omni_music_engine_arc(
            stores,
            Arc::new(SystemClock),
            Arc::clone(&handles),
        )
        .await
        .expect("build engine");

        let gw = engine
            .embedded_gateway()
            .await
            .expect("embedded_gateway init");
        assert!(
            gw.warnings().is_empty(),
            "expected zero composition warnings, got {:?}",
            gw.warnings()
        );
        assert_eq!(gw.assembled().snapshot_handle.pin().branches.len(), 7);

        let _explicit_router = engine
            .embedded_routes_explicit()
            .await
            .expect("embedded_routes_explicit");
    }

    #[tokio::test]
    async fn track2_gap_decide_gql025_unavailable_and_multihead_completed() {
        std::env::set_var("OMNI_DISABLE_KEYCHAIN", "1");
        let dir = TempDir::new().expect("tempdir");
        let handles =
            crate::connectors::OmniRuntimeHandles::for_test(dir.path()).expect("handles");
        let stores = OmniGapStores::open_default(dir.path().join("gap")).expect("stores");
        let engine = OmniGapEngine::build_omni_music_engine_arc(
            stores,
            Arc::new(SystemClock),
            Arc::clone(&handles),
        )
        .await
        .expect("build engine");

        let guest_ctx = engine.build_request_context(&OmniCallerCtx::guest(loopback()), false);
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
            "guest Query.gap.decide should be rejected by Cedar Rule 13"
        );
        let direct_guest_err = engine
            .decide(
                &guest_ctx,
                gap_core::decision::DecideBatchRequest {
                    state_jcs: r#"{"track":"Blue in Green"}"#.to_owned(),
                    questions: vec![gap_core::decision::DecisionQuestionInput {
                        key: "q1".to_owned(),
                        kind: gap_core::decision::DecisionQuestionKind::Choice,
                        instructions: "pick action".to_owned(),
                        criteria: vec![
                            gap_core::decision::DecisionCriterionInput {
                                key: "play".to_owned(),
                                description: "play track".to_owned(),
                            },
                            gap_core::decision::DecisionCriterionInput {
                                key: "skip".to_owned(),
                                description: "skip track".to_owned(),
                            },
                        ],
                    }],
                },
            )
            .await
            .expect_err("direct OmniGapEngine::decide must deny guest via Cedar Rule 13");
        assert_eq!(direct_guest_err.code(), gap_core::error::ErrorCode::Forbidden);

        // 1. S1 absent -> INV-17 UNAVAILABLE without GraphQL failure
        engine.set_typed_s1_backend(None);
        engine.set_s1_backend(None);
        let desktop_ctx = engine.build_request_context(&OmniCallerCtx::desktop(loopback()), false);
        let unavail_resp = engine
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
                                        instructions: "pick action",
                                        criteria: [
                                            { key: "play", description: "play track" },
                                            { key: "search", description: "search track" }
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
        assert!(
            unavail_resp.errors.is_empty(),
            "unavailable decide errors: {:?}",
            unavail_resp.errors
        );
        let unavail = &unavail_resp.data.expect("data")["gap"]["decide"];
        assert_eq!(unavail["status"], "UNAVAILABLE");
        assert_eq!(unavail["model"], "none");
        assert_eq!(unavail["router"], "baseline");
        assert_eq!(unavail["outputTokens"], 0);
        assert_eq!(unavail["answers"], json!([]));

        // 2. Live mock S1 backend across CHOICE + SCORE + NOUL batch
        let app = Router::new().route(
            "/v1/systemone",
            post(|Json(body): Json<JsonValue>| async move {
                let mut answers = serde_json::Map::new();
                if let Some(questions) = body.get("questions").and_then(JsonValue::as_object) {
                    for (qkey, q) in questions {
                        let qtype = q.get("type").and_then(JsonValue::as_str).unwrap_or("choice");
                        let ans = match qtype {
                            "score" => json!({
                                "type": "score",
                                "score": 4.5,
                                "probabilities": { "4": 0.25, "5": 0.75 },
                                "confidence": 0.90
                            }),
                            "noul" => json!({
                                "type": "noul",
                                "noul": 0.93,
                                "confidence": 0.93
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
                        answers.insert(qkey.clone(), ans);
                    }
                }
                Json(json!({
                    "model": "laya-mock",
                    "answers": answers
                }))
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let s1_port = listener.local_addr().expect("local_addr").port();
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
                                    state: { queueSize: 3 },
                                    questions: [
                                        {
                                            key: "q_choice",
                                            kind: CHOICE,
                                            instructions: "choose action",
                                            criteria: [
                                                { key: "play", description: "play now" },
                                                { key: "search", description: "search catalog" }
                                            ]
                                        },
                                        {
                                            key: "q_score",
                                            kind: SCORE,
                                            instructions: "rate relevance",
                                            criteria: [
                                                { key: "1", description: "low match" },
                                                { key: "5", description: "high match" }
                                            ]
                                        },
                                        {
                                            key: "q_noul",
                                            kind: NOUL,
                                            instructions: "confirm intent"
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
        assert!(
            batch_resp.errors.is_empty(),
            "batch decide errors: {:?}",
            batch_resp.errors
        );
        let batch = &batch_resp.data.expect("data")["gap"]["decide"];
        assert_eq!(batch["status"], "COMPLETED");
        assert_eq!(batch["model"], "laya-mock");
        assert_eq!(batch["router"], "s1:laya-mock");
        assert_eq!(batch["outputTokens"], 0);

        let answers = batch["answers"].as_array().expect("answers array");
        assert_eq!(answers.len(), 3);
        let find_ans = |k: &str| {
            answers
                .iter()
                .find(|a| a["key"] == k)
                .expect("expected answer key")
        };
        let a_choice = find_ans("q_choice");
        assert_eq!(a_choice["kind"], "CHOICE");
        assert_eq!(a_choice["choice"], "play");
        assert!(a_choice["confidence"].as_f64().unwrap_or(0.0) > 0.8);

        let a_score = find_ans("q_score");
        assert_eq!(a_score["kind"], "SCORE");
        assert!((a_score["score"].as_f64().unwrap_or(0.0) - 4.5).abs() < 1e-4);

        let a_noul = find_ans("q_noul");
        assert_eq!(a_noul["kind"], "NOUL");
        assert!(a_noul["noul"].as_f64().unwrap_or(0.0) > 0.9);
        assert_eq!(a_noul["yes"], true);
    }

    #[tokio::test]
    async fn track2_a2a_resolve_and_unified_ag_ui_routing() {
        std::env::set_var("OMNI_DISABLE_KEYCHAIN", "1");
        let dir = TempDir::new().expect("tempdir");
        let handles =
            crate::connectors::OmniRuntimeHandles::for_test(dir.path()).expect("handles");
        let stores = OmniGapStores::open_default(dir.path().join("gap")).expect("stores");
        let engine = OmniGapEngine::build_omni_music_engine_arc(
            stores,
            Arc::new(SystemClock),
            Arc::clone(&handles),
        )
        .await
        .expect("build engine");

        // 1. A2A CMP-029 resolve mode returns Ok(None) without queueing a task
        let a2a = OmniA2aTaskBackend::new(
            Arc::clone(&engine),
            Arc::clone(&handles),
            Arc::new(SystemClock),
        );
        let ctx = engine.build_request_context(&OmniCallerCtx::desktop(loopback()), true);
        let mut msg_meta = BTreeMap::new();
        msg_meta.insert(
            "gapMode".to_owned(),
            GapJsonValue::String("resolve".to_owned()),
        );
        let send_req = InboundSendRequest {
            message: A2aMessage {
                message_id: "msg-resolve-1".to_owned(),
                context_id: None,
                task_id: None,
                role: A2aRole::User,
                parts: vec![A2aPart::Text {
                    text: "play midnight jazz".to_owned(),
                    metadata: BTreeMap::new(),
                }],
                metadata: msg_meta,
                extensions: Vec::new(),
                reference_task_ids: Vec::new(),
            },
            return_immediately: false,
            trace: TraceExtension {
                hop: 0,
                path: Vec::new(),
            },
            routing_tenant: None,
        };
        let resolved = a2a
            .handle_text_message(&ctx, "play midnight jazz", &send_req)
            .await
            .expect("handle_text_message resolve");
        assert!(
            resolved.is_none(),
            "gapMode=resolve must return Ok(None) instead of queueing a librarian task"
        );

        // 2. Unified POST /ag-ui routing: forwardedProps.gapql -> AgUiFacade; prompt -> AI Librarian SSE
        let gateway = Arc::new(
            GapHttpGateway::new(
                Arc::clone(&engine),
                Arc::clone(&handles),
                19234,
                false,
                None,
                &[],
            )
            .expect("gateway"),
        );
        let chat_limiter = Mutex::new(crate::pairing::IpRateLimiter::new(
            30,
            Duration::from_secs(60),
        ));
        let heavy_limiter = Mutex::new(crate::pairing::IpRateLimiter::new(
            30,
            Duration::from_secs(60),
        ));

        let gapql_req = Request::builder()
            .method(Method::POST)
            .uri("/ag-ui")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({
                    "threadId": "t-gapql",
                    "runId": "r-gapql",
                    "forwardedProps": {
                        "gapql": "query { system { getAuthInfo { isGuest permission } } }"
                    }
                })
                .to_string(),
            ))
            .expect("gapql req");
        let gapql_resp = gateway
            .handle_module_exchange(
                gapql_req,
                OmniCallerCtx::desktop(loopback()),
                None,
                &chat_limiter,
                &heavy_limiter,
            )
            .await;
        assert_eq!(gapql_resp.status(), StatusCode::OK);
        let gapql_body_bytes = to_bytes(gapql_resp.into_body(), 128 * 1024)
            .await
            .expect("gapql body bytes");
        let gapql_body = String::from_utf8_lossy(&gapql_body_bytes);
        assert!(
            gapql_body.contains("getAuthInfo") || gapql_body.contains("isGuest"),
            "expected AgUiFacade gapql execution output, got: {gapql_body}"
        );

        let chat_req = Request::builder()
            .method(Method::POST)
            .uri("/ag-ui")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({
                    "threadId": "t-chat",
                    "runId": "r-chat",
                    "prompt": "recommend jazz"
                })
                .to_string(),
            ))
            .expect("chat req");
        let chat_resp = gateway
            .handle_module_exchange(
                chat_req,
                OmniCallerCtx::desktop(loopback()),
                None,
                &chat_limiter,
                &heavy_limiter,
            )
            .await;
        assert_eq!(chat_resp.status(), StatusCode::OK);
        let content_type = chat_resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(
            content_type.contains("text/event-stream"),
            "expected SSE response for AI Librarian prompt, got {content_type}"
        );
        let chat_body_bytes = to_bytes(chat_resp.into_body(), 128 * 1024)
            .await
            .expect("chat body bytes");
        let chat_body = String::from_utf8_lossy(&chat_body_bytes);
        assert!(
            chat_body.contains("RUN_STARTED") && chat_body.contains("RUN_FINISHED"),
            "expected AG-UI SSE lifecycle events from unified AI Librarian chat, got: {chat_body}"
        );

        // 3. Hidden field under Accept: application/graphql-response+json -> 400 BAD_REQUEST + GAP_UNKNOWN_FIELD
        let mut gql_headers = axum::http::HeaderMap::new();
        gql_headers.insert(
            axum::http::header::ACCEPT,
            axum::http::HeaderValue::from_static("application/graphql-response+json"),
        );
        gql_headers.insert(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("application/json"),
        );
        let hidden_resp = handle_graphql_http(
            Arc::clone(&gateway),
            OmniCallerCtx::paired("dev-read-only", "read", loopback()),
            gql_headers,
            Body::from(
                json!({
                    "query": "query { sync { getPlaybackState { isPlaying } } }"
                })
                .to_string(),
            ),
            &chat_limiter,
            &heavy_limiter,
        )
        .await;
        assert_eq!(hidden_resp.status(), StatusCode::BAD_REQUEST);
        let hidden_body_bytes = to_bytes(hidden_resp.into_body(), 128 * 1024)
            .await
            .expect("hidden body bytes");
        let hidden_body = String::from_utf8_lossy(&hidden_body_bytes);
        assert!(
            hidden_body.contains("GAP_UNKNOWN_FIELD"),
            "expected GAP_UNKNOWN_FIELD in 400 body, got: {hidden_body}"
        );

        // 4. POST /graphql/stream immediately yields `: ok\n\n` chunk on subscription open (WebKit header flush)
        let mut sub_headers = axum::http::HeaderMap::new();
        sub_headers.insert(
            axum::http::header::ACCEPT,
            axum::http::HeaderValue::from_static("text/event-stream"),
        );
        sub_headers.insert(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("application/json"),
        );
        let sub_resp = handle_graphql_stream_http(
            Arc::clone(&gateway),
            OmniCallerCtx::desktop(loopback()),
            sub_headers,
            Body::from(
                json!({
                    "query": "subscription { libraryUpdated { event detail timestamp_ms } }"
                })
                .to_string(),
            ),
            &chat_limiter,
            &heavy_limiter,
        )
        .await;
        assert_eq!(sub_resp.status(), StatusCode::OK);
        let mut data_stream = sub_resp.into_body().into_data_stream();
        let first_chunk = tokio::time::timeout(
            Duration::from_millis(500),
            futures_util::StreamExt::next(&mut data_stream),
        )
        .await
        .expect("timed out waiting for immediate SSE preamble chunk")
        .expect("subscription stream closed early")
        .expect("subscription stream chunk error");
        assert_eq!(first_chunk.as_ref(), b": ok\n\n");

        // 5. OmniA2aTextAgent uses the same shared CMP-029 path for gapMode=resolve
        let text_agent = engine.a2a_text_agent_for_test();
        let text_agent_res = gap_server::A2aTextAgentHandler::handle_text_message(
            &text_agent,
            &ctx,
            "play midnight jazz",
            &send_req,
        )
        .await
        .expect("OmniA2aTextAgent resolve");
        assert!(
            text_agent_res.is_none(),
            "shared CMP-029 path via OmniA2aTextAgent must also honor gapMode=resolve"
        );

        // 6. Deterministic POST /ag-ui routing: user message text -> Librarian SSE even without LLM settings;
        //    non-chat discovery payload -> AgUiFacade even if LLM settings exist.
        let user_msgs_req = Request::builder()
            .method(Method::POST)
            .uri("/ag-ui")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({
                    "threadId": "t-msgs",
                    "runId": "r-msgs",
                    "messages": [{ "role": "user", "content": "recommend jazz" }]
                })
                .to_string(),
            ))
            .expect("user msgs req");
        let user_msgs_resp = gateway
            .handle_module_exchange(
                user_msgs_req,
                OmniCallerCtx::desktop(loopback()),
                None,
                &chat_limiter,
                &heavy_limiter,
            )
            .await;
        assert_eq!(user_msgs_resp.status(), StatusCode::OK);
        let user_msgs_bytes = to_bytes(user_msgs_resp.into_body(), 128 * 1024)
            .await
            .expect("user msgs body bytes");
        let user_msgs_body = String::from_utf8_lossy(&user_msgs_bytes);
        assert!(
            user_msgs_body.contains("RUN_STARTED") && user_msgs_body.contains("RUN_FINISHED"),
            "expected Librarian SSE for user message without saved LLM, got: {user_msgs_body}"
        );

        let mut saved_settings = crate::app_settings::load_in_dir(&handles.app_data_dir());
        saved_settings.agent_model = "mock-model".to_owned();
        crate::app_settings::save_in_dir(&handles.app_data_dir(), &saved_settings)
            .expect("save settings");
        let non_chat_req = Request::builder()
            .method(Method::POST)
            .uri("/ag-ui")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({
                    "threadId": "t-disc",
                    "runId": "r-disc",
                    "messages": []
                })
                .to_string(),
            ))
            .expect("non chat req");
        let non_chat_resp = gateway
            .handle_module_exchange(
                non_chat_req,
                OmniCallerCtx::desktop(loopback()),
                None,
                &chat_limiter,
                &heavy_limiter,
            )
            .await;
        assert_eq!(
            non_chat_resp.status(),
            StatusCode::OK,
            "non-chat AG-UI payload should go to AgUiFacade instead of 400 Empty prompt even with saved LLM"
        );

        // 7. POST /ag-ui guest caller deviceId binding & reserved "desktop" spoof rejection (#183)
        let guest_dev_body = json!({
            "threadId": "t-guest-dev",
            "runId": "r-guest-dev",
            "prompt": "play jazz",
            "deviceId": "guest-dev-1"
        });
        let (bound_guest, resolved_dev) = resolve_agui_chat_caller(
            OmniCallerCtx::guest(loopback()),
            &guest_dev_body,
            &engine.redactor(),
        )
        .expect("guest with explicit guest-dev-1 should resolve");
        assert_eq!(bound_guest.paired_device_id.as_deref(), Some("guest-dev-1"));
        assert_eq!(resolved_dev.as_deref(), Some("guest-dev-1"));

        let spoof_desktop_err = resolve_agui_chat_caller(
            OmniCallerCtx::guest(loopback()),
            &json!({ "prompt": "hi", "deviceId": "desktop" }),
            &engine.redactor(),
        )
        .expect_err("guest passing deviceId=desktop must be rejected");
        assert_eq!(spoof_desktop_err.code(), gap_core::error::ErrorCode::Forbidden);

        let guest_ok_req = Request::builder()
            .method(Method::POST)
            .uri("/ag-ui")
            .header("content-type", "application/json")
            .body(Body::from(guest_dev_body.to_string()))
            .expect("guest ok req");
        let guest_ok_resp = gateway
            .handle_module_exchange(
                guest_ok_req,
                OmniCallerCtx::guest(loopback()),
                None,
                &chat_limiter,
                &heavy_limiter,
            )
            .await;
        assert_eq!(guest_ok_resp.status(), StatusCode::OK);

        let guest_desktop_req = Request::builder()
            .method(Method::POST)
            .uri("/ag-ui")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({
                    "threadId": "t-guest-spoof",
                    "runId": "r-guest-spoof",
                    "prompt": "play jazz",
                    "deviceId": "desktop"
                })
                .to_string(),
            ))
            .expect("guest spoof req");
        let guest_desktop_resp = gateway
            .handle_module_exchange(
                guest_desktop_req,
                OmniCallerCtx::guest(loopback()),
                None,
                &chat_limiter,
                &heavy_limiter,
            )
            .await;
        assert_eq!(guest_desktop_resp.status(), StatusCode::FORBIDDEN);

        let guest_missing_dev_req = Request::builder()
            .method(Method::POST)
            .uri("/ag-ui")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({
                    "threadId": "t-guest-nodev",
                    "runId": "r-guest-nodev",
                    "prompt": "play jazz"
                })
                .to_string(),
            ))
            .expect("guest no dev req");
        let guest_missing_dev_resp = gateway
            .handle_module_exchange(
                guest_missing_dev_req,
                OmniCallerCtx::guest(loopback()),
                None,
                &chat_limiter,
                &heavy_limiter,
            )
            .await;
        assert_eq!(guest_missing_dev_resp.status(), StatusCode::FORBIDDEN);
    }
}
