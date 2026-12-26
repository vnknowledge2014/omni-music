//! Fail-closed inbound `/gap/ngc/v1/*` and gRPC `gap.ngc.v1.Connector/*` Federation gateway
//! (`FED-002`, `FED-008`, `FED-009`, `FED-010`, `FED-011`, `FED-012`).
//!
//! Disabled (`inbound_enabled = false`) by default; when disabled, `handle_http_or_grpc` fails
//! closed with a `403 Forbidden` GAP JSON error envelope (`GAP_FORBIDDEN`) without falling through
//! to SPA or desktop HTTP routes. Remote peer identities NEVER receive `host:desktop` or
//! `tasks:decide` scopes, and `server_token` / `guest_token` credentials are NEVER accepted.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use apollo_compiler::ast::{OperationType, Value as AstValue};
use apollo_compiler::schema::ExtendedType;
use axum::body::Body;
use axum::http::{header, HeaderName, HeaderValue, Request, Response, StatusCode};
use axum::Router;
use futures_util::{future::join_all, StreamExt as _};
use gap_core::clock::{Clock, SystemClock};
use gap_core::context::{Principal, PrincipalKind, RequestContext};
use gap_core::error::{ErrorCode, GapError, NgcErrorCode, NgcErrorInfo};
use gap_core::ids::{BranchUid, TaskId, TenantId, TenantScope};
use gap_core::joingraph::{JoinCardinality, JoinEdge};
use gap_core::snapshot::{
    BranchDescriptor, BranchStatus, FieldCoordinate, OpKind, OperationDescriptor, SideEffectLevel,
    Snapshot, TrustTier,
};
use gap_core::transport_mode::TransportOrigin;
use gap_core::traits::BoxFuture;
use gap_exec::mutate::{
    canonical_args_hash, verify_approval_proof_v2, ApprovalReplayGuard, DEFAULT_MAX_APPROVAL_TTL_MS,
    MutationExecutionRequest, MutationExecutionResult,
};
use gap_exec::tasks::{SubmitTaskInput, TaskStepKind, TaskStepSpec, TaskStrategy, TaskView};
use gap_ngc_sdk::connector::{BoxStream, CallScope, NgcResult};
use gap_ngc_sdk::core::ServerConfig as SdkServerConfig;
use gap_ngc_sdk::error::{json_map_to_prost_struct, prost_struct_to_json_map_strict};
use gap_ngc_sdk::foreach::ForeachCollector;
use gap_ngc_sdk::peer::{
    capture_outbound_peer_receipt, AuthenticatedPeer, GapPeerReceipt, InboundPeerContext,
    NgcPeerBackend, NgcPeerConfig, NgcPeerService, PeerAction, PeerAuthInput, PeerAuthzDecision,
    PeerBatchQueryResult, PeerIdentityVerifier, PeerPolicyAuthorizer, PeerReceiptHook,
    ANN_PEER_SUBGRAPH_QUERY, HDR_PEER_RECEIPT, HDR_REQUEST_PEER_RECEIPT,
};
use gap_proto::ngc::v1::{
    query_response, Artifact, AuthRequirements, CancelTaskRequest, Capabilities, Complete,
    ConnectorDescription, DescribeRequest, DescribeResponse, Event, Example as ProtoExample,
    GetTaskRequest, MetaSummary, MutateRequest, MutateResponse, MutationOutcome, NgcError,
    OpKind as ProtoOpKind, OperationDescriptor as ProtoOperationDescriptor, Protocol,
    QueryRequest, QueryResponse, RowSetChunk, Selection as ProtoSelection,
    SelectionField as ProtoSelectionField, StartTaskRequest, SubscribeRequest, TaskState,
    TaskStatus as ProtoTaskStatus,
};
use gap_ql::Visibility as _;
use gap_sec::authz::{
    should_log_decision, AuthzAction, AuthzContext, DecisionKind, DecisionLogEntry, DecisionLogger,
    EvalDecision, ResourceAttributes, ResourceKind,
};
use gap_sec::crypto::{base64_encode, blake3_hash, ct_eq, hex_encode};
use gap_store::audit::{AuditChain, AuditEntry, AuditLog};
use gap_store::tasks::TaskStatus as StoreTaskStatus;
use gap_transport::operation::{
    serialize_errors_envelope_with_redactor, CONTENT_TYPE_APPLICATION_JSON,
};
use serde_json::{json, Map as JsonMap, Value as JsonValue};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt as _;
use uuid::Uuid;

use crate::connectors::{prost_struct_to_map, OmniRuntimeHandles};
use crate::gap_gateway::caller_ctx::{scope_caller_ctx, OmniCallerCtx};
use crate::gap_gateway::engine::OmniGapEngine;
use crate::gap_gateway::visibility::{classification_for_operation, OmniVisibility};
use crate::gap_gateway::{omni_tenant_id, OMNI_MAX_HOPS, OMNI_NODE_ID, OMNI_TENANT_ID};

#[derive(Debug, Clone)]
struct PeerDenyDetail {
    reason: &'static str,
    message: String,
    policy_id: Option<String>,
    operation: Option<String>,
}

tokio::task_local! {
    static PEER_RECEIPT_SLOT: Arc<Mutex<Option<GapPeerReceipt>>>;
    static PEER_DENY_REASON_SLOT: Arc<Mutex<Option<PeerDenyDetail>>>;
}

fn record_peer_deny_reason(detail: PeerDenyDetail) {
    let _ = PEER_DENY_REASON_SLOT.try_with(|slot| {
        if let Ok(mut guard) = slot.lock() {
            *guard = Some(detail);
        }
    });
}

fn peer_required_scope_for_op(
    branch: &str,
    op_id: &str,
    field_name: &str,
    side_effect: SideEffectLevel,
) -> &'static str {
    let is_read_media = matches!(
        op_id,
        "media.searchYoutube"
            | "media.youtubeMix"
            | "media.fetchLyrics"
            | "media.webSearch"
            | "media.imageSearch"
            | "media.searchHeadphoneEq"
            | "media.downloadProgress"
    ) || matches!(
        field_name,
        "searchYoutube"
            | "youtubeMix"
            | "fetchLyrics"
            | "webSearch"
            | "imageSearch"
            | "searchHeadphoneEq"
            | "downloadProgress"
    );
    let is_read_mutation = matches!(
        op_id,
        "rooms.roomJoin"
            | "rooms.roomLeave"
            | "rooms.roomHeartbeat"
            | "rooms.roomPlaybackReady"
            | "rooms.roomRequestAdd"
            | "rooms.roomRequestVote"
            | "rooms.roomRequestRemove"
            | "rooms.roomReport"
            | "librarian.agentChat"
    ) || matches!(
        field_name,
        "roomJoin"
            | "roomLeave"
            | "roomHeartbeat"
            | "roomPlaybackReady"
            | "roomRequestAdd"
            | "roomRequestVote"
            | "roomRequestRemove"
            | "roomReport"
            | "agentChat"
    );
    let is_playback_excluded_read = matches!(
        op_id,
        "sync.getPlaybackState" | "audio.audioStop"
    ) || matches!(field_name, "getPlaybackState" | "audioStop");

    if (side_effect == SideEffectLevel::None && !is_playback_excluded_read)
        || is_read_media
        || is_read_mutation
    {
        return "read";
    }

    let is_write_only_room_op = matches!(
        op_id,
        "rooms.roomCreate"
            | "rooms.roomUpdate"
            | "rooms.roomDelete"
            | "rooms.roomKick"
            | "rooms.roomSetRole"
            | "rooms.roomSaveAsPlaylist"
    ) || matches!(
        field_name,
        "roomCreate"
            | "roomUpdate"
            | "roomDelete"
            | "roomKick"
            | "roomSetRole"
            | "roomSaveAsPlaylist"
    );
    if branch == "sync"
        || matches!(op_id, "audio.audioStop" | "media.insertStreamTrack")
        || matches!(field_name, "audioStop" | "insertStreamTrack")
        || (branch == "rooms" && !is_write_only_room_op)
    {
        return "playback";
    }

    "write"
}

fn peer_op_requires_approval(op_id: &str, field_name: &str, side_effect: SideEffectLevel) -> bool {
    matches!(
        side_effect,
        SideEffectLevel::Irreversible | SideEffectLevel::Unknown
    ) || matches!(
        op_id,
        "library.deleteTrack" | "library.deleteTrackPermanently" | "librarian.clearAgentMemories"
    ) || matches!(
        field_name,
        "deleteTrack" | "deleteTrackPermanently" | "clearAgentMemories"
    )
}

const PEER_ALLOWED_SCOPES: &[&str] = &["read", "playback", "write"];

fn peer_default_scopes() -> Vec<String> {
    PEER_ALLOWED_SCOPES
        .iter()
        .map(|s| (*s).to_owned())
        .collect()
}

fn filter_peer_scopes(scopes: &[String]) -> Vec<String> {
    scopes
        .iter()
        .filter(|s| PEER_ALLOWED_SCOPES.contains(&s.as_str()))
        .cloned()
        .collect()
}

fn normalize_peer_device_id(subject: &str) -> String {
    let mut rest = subject.trim();
    while let Some(stripped) = rest.strip_prefix("peer:") {
        rest = stripped.trim();
    }
    if rest.is_empty() {
        "peer:anonymous".to_owned()
    } else {
        format!("peer:{rest}")
    }
}

fn peer_caller_ctx(ctx: &InboundPeerContext, permission: &str) -> OmniCallerCtx {
    let peer_sub = ctx
        .peer
        .as_ref()
        .map_or("anonymous", |p| p.subject.as_str());
    let perm = match permission {
        "write" | "playback" | "read" => permission,
        _ => "read",
    };
    let mut caller = OmniCallerCtx::paired(
        normalize_peer_device_id(peer_sub),
        perm,
        IpAddr::from([127, 0, 0, 1]),
    );
    caller.is_desktop_ipc = false;
    caller.taint_risk_score = if ctx.tainted_dataflow { 100 } else { 0 };
    caller
}

fn derive_permission_from_scopes(scopes: &[String]) -> &'static str {
    if scopes.iter().any(|s| s == "write") {
        "write"
    } else if scopes.iter().any(|s| s == "playback") {
        "playback"
    } else {
        "read"
    }
}

fn build_peer_request_context(
    engine: &OmniGapEngine,
    ctx: &InboundPeerContext,
    caller: &OmniCallerCtx,
) -> RequestContext {
    let mut req_ctx = engine.build_request_context(caller, false);
    if !ctx.request_id.trim().is_empty() {
        if let Ok(parsed) = Uuid::parse_str(ctx.request_id.trim()) {
            req_ctx.request_id = parsed;
        }
    }
    req_ctx.hop = u8::try_from(ctx.forwarded_ctx.hop_count).unwrap_or(u8::MAX);
    req_ctx.trace.path.clone_from(&ctx.forwarded_ctx.trace_path);
    if !ctx.idempotency_key.trim().is_empty() {
        req_ctx.idempotency_key = gap_core::ids::IdempotencyKey::new(&ctx.idempotency_key).ok();
    }
    let peer_fp = ctx.peer.as_ref().and_then(|p| p.spiffe_id.as_deref());
    req_ctx.principal = req_ctx
        .principal
        .with_transport_origin(TransportOrigin::HttpServer, None, peer_fp);
    req_ctx
}

fn forbidden_error() -> NgcErrorInfo {
    NgcErrorInfo::new(NgcErrorCode::PermissionDenied, "access denied")
}

fn is_reserved_local_principal_id(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "desktop" | "agent:desktop" | "admin-web" | "guest" | "omni-music-hub"
    ) || lower.starts_with("agent:")
        || lower.starts_with("human:")
        || lower.starts_with("paired:")
        || lower.starts_with("desktop:")
        || lower.starts_with("local:")
}

fn sanitize_unverified_peer_subject(claimed: Option<String>) -> String {
    match claimed {
        Some(raw) => {
            let mut rest = raw.trim();
            while let Some(stripped) = rest.strip_prefix("peer:") {
                rest = stripped.trim();
            }
            if rest.is_empty() {
                "peer:federated".to_owned()
            } else {
                format!("peer:{rest}")
            }
        }
        None => "peer:federated".to_owned(),
    }
}

fn json_value_to_prost_struct(val: &JsonValue) -> prost_types::Struct {
    match val {
        JsonValue::Object(map) => json_map_to_prost_struct(map),
        other => {
            let mut map = JsonMap::new();
            map.insert("value".to_owned(), other.clone());
            json_map_to_prost_struct(&map)
        }
    }
}

/// Dedicated mTLS + BLAKE3 peer bearer identity verifier (`FED-008`).
///
/// Rejects unauthenticated callers and NEVER accepts desktop `server_token` or `guest_token`.
/// Never grants `"host:desktop"` or `"tasks:decide"` scopes.
#[derive(Clone)]
pub struct OmniPeerIdentityVerifier {
    inbound_enabled: Arc<AtomicBool>,
    peer_token_hash: Arc<RwLock<Option<String>>>,
}

impl OmniPeerIdentityVerifier {
    /// Creates an identity verifier gated by `inbound_enabled` and `peer_token_hash`.
    #[must_use]
    pub fn new(
        inbound_enabled: Arc<AtomicBool>,
        peer_token_hash: Arc<RwLock<Option<String>>>,
    ) -> Self {
        Self {
            inbound_enabled,
            peer_token_hash,
        }
    }
}

impl fmt::Debug for OmniPeerIdentityVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OmniPeerIdentityVerifier")
            .field(
                "inbound_enabled",
                &self.inbound_enabled.load(Ordering::Acquire),
            )
            .finish_non_exhaustive()
    }
}

impl PeerIdentityVerifier for OmniPeerIdentityVerifier {
    fn verify<'a>(
        &'a self,
        input: PeerAuthInput<'a>,
    ) -> BoxFuture<'a, NgcResult<AuthenticatedPeer>> {
        let enabled = self.inbound_enabled.load(Ordering::Acquire);
        let expected_hash_opt = self
            .peer_token_hash
            .read()
            .ok()
            .and_then(|g| g.clone())
            .map(|s| s.to_ascii_lowercase());
        let has_mtls = input.tls_evidence.is_some_and(|e| e.chain_verified);
        let verified_spiffe = input
            .tls_evidence
            .filter(|e| e.chain_verified)
            .and_then(|e| {
                e.san_uris
                    .iter()
                    .find(|u| u.starts_with("spiffe://"))
                    .cloned()
            });
        let mtls_subject = verified_spiffe.clone().or_else(|| {
            input
                .tls_evidence
                .filter(|e| e.chain_verified)
                .and_then(|e| {
                    e.subject_dn
                        .clone()
                        .filter(|s| !s.trim().is_empty())
                        .or_else(|| e.sha256_thumbprint.clone().filter(|s| !s.trim().is_empty()))
                })
        });
        let bearer = input.bearer_token.map(str::to_owned);
        let claimed_tenant = input.claimed_tenant_id.trim().to_owned();
        let claimed_subject = input
            .claimed_principal
            .map(|p| p.id.clone())
            .filter(|s| !s.trim().is_empty());
        let claimed_delegation = input
            .claimed_principal
            .map(|p| p.delegation_chain.clone())
            .unwrap_or_default();

        Box::pin(async move {
            if !enabled {
                return Err(NgcErrorInfo::new(
                    NgcErrorCode::PermissionDenied,
                    "federation inbound peer RPCs are disabled",
                ));
            }
            if !claimed_tenant.is_empty() && claimed_tenant != OMNI_TENANT_ID {
                return Err(NgcErrorInfo::new(
                    NgcErrorCode::PermissionDenied,
                    "tenant mismatch between peer credential and CallContext",
                ));
            }
            if claimed_subject
                .as_deref()
                .is_some_and(is_reserved_local_principal_id)
                || claimed_delegation
                    .iter()
                    .any(|actor| is_reserved_local_principal_id(actor))
            {
                return Err(forbidden_error());
            }

            if let Some(token) = bearer {
                let trimmed = token.trim();
                if trimmed.is_empty() {
                    return Err(NgcErrorInfo::new(
                        NgcErrorCode::Unauthenticated,
                        "empty peer bearer token",
                    ));
                }
                let Some(expected_hash) = expected_hash_opt else {
                    return Err(NgcErrorInfo::new(
                        NgcErrorCode::Unauthenticated,
                        "peer bearer token is not configured",
                    ));
                };
                let actual_hash = hex_encode(&blake3_hash(trimmed.as_bytes()));
                if !ct_eq(expected_hash.as_bytes(), actual_hash.as_bytes()) {
                    return Err(NgcErrorInfo::new(
                        NgcErrorCode::Unauthenticated,
                        "invalid peer bearer credentials",
                    ));
                }
                let subject = verified_spiffe
                    .clone()
                    .unwrap_or_else(|| sanitize_unverified_peer_subject(claimed_subject));
                return Ok(AuthenticatedPeer {
                    subject,
                    tenant_id: OMNI_TENANT_ID.to_owned(),
                    spiffe_id: verified_spiffe,
                    scopes: peer_default_scopes(),
                    delegation_chain: claimed_delegation,
                    verified_via_mtls: has_mtls,
                    verified_via_token: true,
                });
            }

            if has_mtls {
                if let Some(subject) = mtls_subject {
                    let safe_subject =
                        if verified_spiffe.is_some() || !is_reserved_local_principal_id(&subject) {
                            subject
                        } else {
                            sanitize_unverified_peer_subject(Some(subject))
                        };
                    return Ok(AuthenticatedPeer {
                        subject: safe_subject,
                        tenant_id: OMNI_TENANT_ID.to_owned(),
                        spiffe_id: verified_spiffe,
                        scopes: peer_default_scopes(),
                        delegation_chain: claimed_delegation,
                        verified_via_mtls: true,
                        verified_via_token: false,
                    });
                }
            }

            Err(NgcErrorInfo::new(
                NgcErrorCode::Unauthenticated,
                "missing peer bearer token or verified mTLS client certificate",
            ))
        })
    }
}

/// Kernel-authenticated Unix Domain Socket (`unix://`, `FED-020`) peer identity verifier.
///
/// Connections reach this verifier only after `gap_ngc_sdk::uds::serve_uds_with_listener`
/// verifies kernel `SO_PEERCRED`/`LOCAL_PEERCRED` (`peer_uid == owner_uid`) on a `0700` dir /
/// `0600` non-symlink socket. Per `FED-027` (`UdsPeerTransport` zero-bearer-passthrough), an
/// absent bearer token is accepted for same-UID local Supergraphs; if a bearer token IS sent,
/// it MUST match `peer_token_hash` in constant time. Never grants `host:desktop` or `tasks:decide`.
pub struct OmniUdsPeerIdentityVerifier {
    uds_enabled: Arc<AtomicBool>,
    peer_token_hash: Arc<RwLock<Option<String>>>,
}

impl OmniUdsPeerIdentityVerifier {
    #[must_use]
    pub fn new(
        uds_enabled: Arc<AtomicBool>,
        peer_token_hash: Arc<RwLock<Option<String>>>,
    ) -> Self {
        Self {
            uds_enabled,
            peer_token_hash,
        }
    }
}

impl fmt::Debug for OmniUdsPeerIdentityVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OmniUdsPeerIdentityVerifier")
            .field("uds_enabled", &self.uds_enabled.load(Ordering::Acquire))
            .finish_non_exhaustive()
    }
}

impl PeerIdentityVerifier for OmniUdsPeerIdentityVerifier {
    fn verify<'a>(
        &'a self,
        input: PeerAuthInput<'a>,
    ) -> BoxFuture<'a, NgcResult<AuthenticatedPeer>> {
        let enabled = self.uds_enabled.load(Ordering::Acquire);
        let expected_hash_opt = self
            .peer_token_hash
            .read()
            .ok()
            .and_then(|g| g.clone())
            .map(|s| s.to_ascii_lowercase());
        let bearer = input.bearer_token.map(str::to_owned);
        let claimed_tenant = input.claimed_tenant_id.trim().to_owned();
        let claimed_subject = input
            .claimed_principal
            .map(|p| p.id.clone())
            .filter(|s| !s.trim().is_empty());
        let claimed_delegation = input
            .claimed_principal
            .map(|p| p.delegation_chain.clone())
            .unwrap_or_default();

        Box::pin(async move {
            if !enabled {
                return Err(NgcErrorInfo::new(
                    NgcErrorCode::PermissionDenied,
                    "NGC-over-UDS local peer listener is disabled",
                ));
            }
            if !claimed_tenant.is_empty() && claimed_tenant != OMNI_TENANT_ID {
                return Err(NgcErrorInfo::new(
                    NgcErrorCode::PermissionDenied,
                    "tenant mismatch between UDS peer credential and CallContext",
                ));
            }
            if claimed_subject
                .as_deref()
                .is_some_and(is_reserved_local_principal_id)
                || claimed_delegation
                    .iter()
                    .any(|actor| is_reserved_local_principal_id(actor))
            {
                return Err(forbidden_error());
            }

            if let Some(token) = bearer {
                let trimmed = token.trim();
                if trimmed.is_empty() {
                    return Err(NgcErrorInfo::new(
                        NgcErrorCode::Unauthenticated,
                        "empty peer bearer token",
                    ));
                }
                let Some(expected_hash) = expected_hash_opt else {
                    return Err(NgcErrorInfo::new(
                        NgcErrorCode::Unauthenticated,
                        "peer bearer token is not configured",
                    ));
                };
                let actual_hash = hex_encode(&blake3_hash(trimmed.as_bytes()));
                if !ct_eq(expected_hash.as_bytes(), actual_hash.as_bytes()) {
                    return Err(NgcErrorInfo::new(
                        NgcErrorCode::Unauthenticated,
                        "invalid peer bearer credentials",
                    ));
                }
                let subject = sanitize_unverified_peer_subject(claimed_subject);
                return Ok(AuthenticatedPeer {
                    subject,
                    tenant_id: OMNI_TENANT_ID.to_owned(),
                    spiffe_id: None,
                    scopes: peer_default_scopes(),
                    delegation_chain: claimed_delegation,
                    verified_via_mtls: false,
                    verified_via_token: true,
                });
            }

            let subject = claimed_subject
                .map(|s| sanitize_unverified_peer_subject(Some(s)))
                .unwrap_or_else(|| "uds-peer".to_owned());
            Ok(AuthenticatedPeer {
                subject,
                tenant_id: OMNI_TENANT_ID.to_owned(),
                spiffe_id: None,
                scopes: peer_default_scopes(),
                delegation_chain: claimed_delegation,
                verified_via_mtls: false,
                verified_via_token: false,
            })
        })
    }
}

/// Cedar policy authorizer + Ed25519 `ApprovalProof` verifier (`FED-008`, `FED-010`, `FED-011`).
#[derive(Clone)]
pub struct OmniPeerPolicyAuthorizer {
    inbound_enabled: Arc<AtomicBool>,
    engine: Arc<OmniGapEngine>,
    replay_guard: Arc<ApprovalReplayGuard>,
    transport_origin: TransportOrigin,
    peer_uid: Option<u32>,
}

impl OmniPeerPolicyAuthorizer {
    /// Creates a policy authorizer evaluating `engine.policy()` and `ApprovalProof` replay guard.
    #[must_use]
    pub fn new(inbound_enabled: Arc<AtomicBool>, engine: Arc<OmniGapEngine>) -> Self {
        Self::new_with_origin(inbound_enabled, engine, TransportOrigin::HttpServer, None)
    }

    /// Creates a policy authorizer stamping a specific [`TransportOrigin`] and optional Unix UID.
    #[must_use]
    pub fn new_with_origin(
        inbound_enabled: Arc<AtomicBool>,
        engine: Arc<OmniGapEngine>,
        transport_origin: TransportOrigin,
        peer_uid: Option<u32>,
    ) -> Self {
        Self {
            inbound_enabled,
            engine,
            replay_guard: Arc::new(ApprovalReplayGuard::new()),
            transport_origin,
            peer_uid,
        }
    }
}

impl fmt::Debug for OmniPeerPolicyAuthorizer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OmniPeerPolicyAuthorizer")
            .field(
                "inbound_enabled",
                &self.inbound_enabled.load(Ordering::Acquire),
            )
            .finish_non_exhaustive()
    }
}

impl PeerPolicyAuthorizer for OmniPeerPolicyAuthorizer {
    fn authorize<'a>(
        &'a self,
        peer: &'a AuthenticatedPeer,
        action: PeerAction,
        operation: &'a str,
        ctx: &'a InboundPeerContext,
    ) -> BoxFuture<'a, NgcResult<PeerAuthzDecision>> {
        let enabled = self.inbound_enabled.load(Ordering::Acquire);
        let engine = Arc::clone(&self.engine);
        let snap = pinned_snapshot(ctx, &engine);
        let peer_clone = peer.clone();
        let op_str = operation.to_owned();
        let ctx_clone = ctx.clone();

        Box::pin(async move {
            if !enabled
                || is_reserved_local_principal_id(&peer_clone.subject)
                || peer_clone
                    .delegation_chain
                    .iter()
                    .any(|actor| is_reserved_local_principal_id(actor))
            {
                return Ok(PeerAuthzDecision {
                    allowed: false,
                    tainted_dataflow: ctx_clone.tainted_dataflow,
                    embedding_space: ctx_clone.embedding_space,
                    effective_scopes: Vec::new(),
                });
            }

            let policy = engine.policy();
            let tenant = TenantId::new(&peer_clone.tenant_id).unwrap_or_else(|_| omni_tenant_id());
            let kind = if peer_clone.delegation_chain.is_empty() {
                PrincipalKind::Service
            } else {
                PrincipalKind::Agent
            };
            let mut principal = Principal::new(peer_clone.subject.clone(), kind, tenant.clone());
            let effective_scopes = filter_peer_scopes(&peer_clone.scopes);
            principal.scopes = effective_scopes.iter().cloned().collect();
            let principal = principal.with_transport_origin(self.transport_origin, self.peer_uid, None);

            let authz_action = match action {
                PeerAction::Mutate => AuthzAction::Mutate,
                PeerAction::Describe
                | PeerAction::Explain
                | PeerAction::Sketch
                | PeerAction::GetTask
                | PeerAction::WatchTask => AuthzAction::Discover,
                PeerAction::StartTask => AuthzAction::SubmitTask,
                PeerAction::CancelTask => AuthzAction::CancelTask,
                PeerAction::Query | PeerAction::Subscribe => AuthzAction::Execute,
            };

            let resolved = resolve_peer_operation(&snap, &op_str);
            let matched_branch = resolved.map(|(_, bd, _)| bd);
            let matched_op = resolved.map(|(_, _, od)| od);
            let schema_field =
                resolve_peer_schema_field(&snap, &op_str, matched_branch, matched_op);

            let is_builtin_task_control = matches!(
                action,
                PeerAction::Describe
                    | PeerAction::Explain
                    | PeerAction::GetTask
                    | PeerAction::CancelTask
                    | PeerAction::WatchTask
            ) || (matches!(action, PeerAction::StartTask)
                && matches!(op_str.as_str(), "gap.task" | "gap.submitTask" | "gapql"))
                || (matches!(action, PeerAction::Query) && op_str == ANN_PEER_SUBGRAPH_QUERY);

            let branch_slug = matched_branch.map_or_else(
                || {
                    if is_builtin_task_control {
                        "librarian"
                    } else {
                        "peer"
                    }
                },
                |bd| bd.id.as_str(),
            );
            let resource_trust = if is_builtin_task_control {
                matched_branch.map_or(TrustTier::T0, |bd| bd.trust)
            } else {
                matched_branch.map_or(TrustTier::T2, |bd| bd.trust)
            };

            let mutate_side_effect =
                matched_op.map_or(SideEffectLevel::Unknown, |op| op.side_effect.level);
            let effective_side_effect = if matches!(action, PeerAction::Mutate) {
                mutate_side_effect
            } else {
                SideEffectLevel::None
            };
            let canonical_op_id =
                matched_op.map_or_else(|| op_str.clone(), |od| od.id.as_str().to_owned());
            let field_name = matched_op
                .map(|od| od.id.name())
                .unwrap_or_else(|| op_str.split('.').next_back().unwrap_or(&op_str));
            let derived_classification = derive_operation_classification(
                &canonical_op_id,
                field_name,
                schema_field.as_ref(),
            );
            if derived_classification == "host:desktop" {
                let dl = engine.decision_log();
                if should_log_decision(
                    DecisionKind::Deny,
                    authz_action,
                    &ctx_clone.request_id,
                    &canonical_op_id,
                ) {
                    dl.record(DecisionLogEntry {
                        request_id: ctx_clone.request_id.clone(),
                        principal_chain: vec![peer_clone.subject.clone()],
                        action: authz_action,
                        resource_id: canonical_op_id.clone(),
                        decision: DecisionKind::Deny,
                        policy_version_hex: policy.policy_version_hex().to_owned(),
                        determining_policy_ids: vec!["peer-inbound-forbid-host-desktop".to_owned()],
                    });
                }
                record_peer_deny_reason(PeerDenyDetail {
                    reason: "HOST_DESKTOP_REQUIRED",
                    message: format!(
                        "operation `{canonical_op_id}` requires `host:desktop` scope and is unavailable to remote federation peers"
                    ),
                    policy_id: Some("forbid-service-host-desktop".to_owned()),
                    operation: Some(canonical_op_id.clone()),
                });
                return Ok(PeerAuthzDecision {
                    allowed: false,
                    tainted_dataflow: ctx_clone.tainted_dataflow,
                    embedding_space: ctx_clone.embedding_space,
                    effective_scopes: Vec::new(),
                });
            }

            let mut op_res = ResourceAttributes::operation(
                canonical_op_id,
                tenant.clone(),
                branch_slug,
                resource_trust,
                effective_side_effect,
            );
            if let Some(bd) = matched_branch {
                op_res.status = bd.status;
            }
            if let Some(od) = matched_op {
                op_res.group = od.group.to_string();
            }
            op_res.classification = derived_classification.clone();

            let mut spaces_to_check: Vec<String> = Vec::new();
            if let Some(ref s) = ctx_clone.embedding_space {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    spaces_to_check.push(trimmed.to_owned());
                }
            }
            for s in &ctx_clone.candidate_embedding_spaces {
                let trimmed = s.trim();
                if !trimmed.is_empty()
                    && !spaces_to_check.iter().any(|existing| existing == trimmed)
                {
                    spaces_to_check.push(trimmed.to_owned());
                }
            }
            op_res.space = ctx_clone
                .embedding_space
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| (spaces_to_check.len() == 1).then(|| spaces_to_check[0].clone()));

            let delegators: Vec<Principal> = peer_clone
                .delegation_chain
                .iter()
                .map(|actor_id| {
                    let dk = if actor_id.starts_with("svc:") || actor_id.starts_with("spiffe://") {
                        PrincipalKind::Service
                    } else {
                        PrincipalKind::Agent
                    };
                    let mut d = Principal::new(actor_id.clone(), dk, tenant.clone());
                    d.scopes.clone_from(&principal.scopes);
                    d
                })
                .collect();

            let mut authz_ctx = AuthzContext::minimal(tenant.clone());
            authz_ctx.tainted_dataflow = ctx_clone.tainted_dataflow;
            authz_ctx.risk_score = if ctx_clone.tainted_dataflow { 100 } else { 0 };
            authz_ctx.hop =
                i64::from(u8::try_from(ctx_clone.forwarded_ctx.hop_count).unwrap_or(u8::MAX));
            authz_ctx.scopes.clone_from(&principal.scopes);
            if matches!(action, PeerAction::Mutate) {
                // `NgcPeerService::mutate` validates `MutateRequest.approval` via `verify_approval`
                // immediately after `authorize_action`, and `OmniPeerBackend::mutate` re-evaluates
                // `MutationPipeline` with the real approval + risk_score = 100 on taint.
                authz_ctx.approved = true;
                authz_ctx.approver_is_different = true;
            }

            let mut eval_candidates: Vec<ResourceAttributes> = Vec::with_capacity(5);
            let mut primary_op = op_res.clone();
            primary_op.kind = ResourceKind::Operation;
            eval_candidates.push(primary_op);
            let mut primary_el = op_res.clone();
            primary_el.kind = ResourceKind::Element;
            eval_candidates.push(primary_el);
            let coord_id = schema_field
                .as_ref()
                .map(|(root_ty, f_name, _)| format!("{root_ty}.{f_name}"));
            if let Some(ref cid) = coord_id {
                if *cid != op_res.id {
                    let mut coord_el = op_res.clone();
                    coord_el.kind = ResourceKind::Element;
                    coord_el.id = cid.clone();
                    eval_candidates.push(coord_el);
                    let mut coord_op = op_res.clone();
                    coord_op.kind = ResourceKind::Operation;
                    coord_op.id = cid.clone();
                    eval_candidates.push(coord_op);
                }
            }
            if let Some((_, _, fd)) = schema_field {
                let ret_ty = fd.ty.inner_named_type().as_str();
                if !matches!(ret_ty, "Query" | "Mutation" | "Subscription")
                    && matches!(
                        snap.schema.types.get(ret_ty),
                        Some(
                            ExtendedType::Object(_)
                                | ExtendedType::Interface(_)
                                | ExtendedType::Union(_)
                        )
                    )
                    && ret_ty != op_res.id
                {
                    let mut ret_el = op_res.clone();
                    ret_el.kind = ResourceKind::Element;
                    ret_el.id = ret_ty.to_owned();
                    eval_candidates.push(ret_el);
                }
            }

            let mut explicit_forbid_hit: Option<(String, EvalDecision)> = None;
            let mut any_allowed_hit: Option<(String, EvalDecision)> = None;
            let mut fallback_hit: Option<(String, EvalDecision)> = None;
            for cand in &eval_candidates {
                let eval = policy.evaluate_with_delegators(
                    &principal,
                    &delegators,
                    authz_action,
                    cand,
                    &authz_ctx,
                );
                if fallback_hit.is_none() {
                    fallback_hit = Some((cand.id.clone(), eval.clone()));
                }
                if eval.decision == DecisionKind::Deny && !eval.determining_policies.is_empty() {
                    explicit_forbid_hit = Some((cand.id.clone(), eval));
                    break;
                }
                if eval.decision == DecisionKind::Allow
                    && any_allowed_hit.is_none()
                    && (cand.id == op_res.id || coord_id.as_deref() == Some(cand.id.as_str()))
                {
                    any_allowed_hit = Some((cand.id.clone(), eval));
                }
            }

            let (mut allowed, logged_res_id, logged_eval) =
                if let Some((id, eval)) = explicit_forbid_hit {
                    (false, id, eval)
                } else if let Some((id, eval)) = any_allowed_hit {
                    (true, id, eval)
                } else if let Some((id, eval)) = fallback_hit {
                    (false, id, eval)
                } else {
                    (
                        false,
                        op_res.id.clone(),
                        policy.evaluate_with_delegators(
                            &principal,
                            &delegators,
                            authz_action,
                            &op_res,
                            &authz_ctx,
                        ),
                    )
                };

            let dl = engine.decision_log();
            let logged_res_id_for_deny = logged_res_id.clone();
            if should_log_decision(
                logged_eval.decision,
                authz_action,
                &ctx_clone.request_id,
                &logged_res_id,
            ) {
                dl.record(DecisionLogEntry {
                    request_id: ctx_clone.request_id.clone(),
                    principal_chain: logged_eval.evaluated_actors.clone(),
                    action: authz_action,
                    resource_id: logged_res_id,
                    decision: logged_eval.decision,
                    policy_version_hex: policy.policy_version_hex().to_owned(),
                    determining_policy_ids: logged_eval.determining_policies.clone(),
                });
            }

            if !allowed {
                let first_policy = logged_eval.determining_policies.first().cloned();
                let is_t2_denied = logged_eval
                    .determining_policies
                    .iter()
                    .any(|p| p == "forbid-untrusted-non-media-t2");
                let (reason, message) = if is_t2_denied {
                    (
                        "UNTRUSTED_T2_BRANCH",
                        format!(
                            "untrusted T2 branch operation `{logged_res_id_for_deny}` is denied by policy"
                        ),
                    )
                } else {
                    (
                        "INSUFFICIENT_SCOPE",
                        format!(
                            "peer scopes {effective_scopes:?} do not permit `{logged_res_id_for_deny}`"
                        ),
                    )
                };
                record_peer_deny_reason(PeerDenyDetail {
                    reason,
                    message,
                    policy_id: first_policy,
                    operation: Some(logged_res_id_for_deny),
                });
            }

            if allowed {
                for space in &spaces_to_check {
                    let mut space_res = ResourceAttributes::embedding_space(
                        space.clone(),
                        tenant.clone(),
                        branch_slug,
                        resource_trust,
                        effective_side_effect,
                    );
                    if let Some(bd) = matched_branch {
                        space_res.status = bd.status;
                    }
                    if let Some(od) = matched_op {
                        space_res.group = od.group.to_string();
                    }
                    space_res.classification = derived_classification.clone();
                    let space_eval = policy.evaluate_with_delegators(
                        &principal,
                        &delegators,
                        authz_action,
                        &space_res,
                        &authz_ctx,
                    );
                    if should_log_decision(
                        space_eval.decision,
                        authz_action,
                        &ctx_clone.request_id,
                        &space_res.id,
                    ) {
                        dl.record(DecisionLogEntry {
                            request_id: ctx_clone.request_id.clone(),
                            principal_chain: space_eval.evaluated_actors.clone(),
                            action: authz_action,
                            resource_id: space_res.id.clone(),
                            decision: space_eval.decision,
                            policy_version_hex: policy.policy_version_hex().to_owned(),
                            determining_policy_ids: space_eval.determining_policies.clone(),
                        });
                    }
                    if space_eval.decision != DecisionKind::Allow {
                        record_peer_deny_reason(PeerDenyDetail {
                            reason: "INSUFFICIENT_SCOPE",
                            message: format!(
                                "peer scopes {effective_scopes:?} do not permit embedding space `{}`",
                                space_res.id
                            ),
                            policy_id: space_eval.determining_policies.first().cloned(),
                            operation: Some(space_res.id.clone()),
                        });
                        allowed = false;
                        break;
                    }
                }
            }

            Ok(PeerAuthzDecision {
                allowed,
                tainted_dataflow: ctx_clone.tainted_dataflow,
                embedding_space: ctx_clone.embedding_space,
                effective_scopes,
            })
        })
    }

    fn verify_approval<'a>(
        &'a self,
        peer: &'a AuthenticatedPeer,
        req: &'a MutateRequest,
        ctx: &'a InboundPeerContext,
    ) -> BoxFuture<'a, NgcResult<()>> {
        let Some(ref proof) = req.approval else {
            if req.dry_run {
                return Box::pin(async { Ok(()) });
            }
            if ctx.tainted_dataflow {
                let op_name = req.operation.clone();
                record_peer_deny_reason(PeerDenyDetail {
                    reason: "TAINTED_DATAFLOW_APPROVAL_REQUIRED",
                    message: format!(
                        "Rule-of-Two taintedDataflow barrier: `{op_name}` requires a signed gap-approval-v2 ApprovalProof after untrusted T2 dataflow"
                    ),
                    policy_id: Some("forbid-mutate-tainted-dataflow".to_owned()),
                    operation: Some(op_name),
                });
                return Box::pin(async {
                    Err(NgcErrorInfo::new(
                        NgcErrorCode::PermissionDenied,
                        "missing required ApprovalProof",
                    ))
                });
            }
            let snap = pinned_snapshot(ctx, &self.engine);
            let requires_approval = match resolve_peer_operation(&snap, &req.operation) {
                Some((_, bd, od)) => {
                    let op_name = od.id.name();
                    let qualified_op = od.id.as_str();
                    let schema_field =
                        resolve_peer_schema_field(&snap, qualified_op, Some(bd), Some(od));
                    let classification = derive_operation_classification(
                        qualified_op,
                        op_name,
                        schema_field.as_ref(),
                    );
                    classification == "host:desktop"
                        || peer_op_requires_approval(qualified_op, op_name, od.side_effect.level)
                }
                None => true,
            };
            if requires_approval {
                let op_name = req.operation.clone();
                record_peer_deny_reason(PeerDenyDetail {
                    reason: "IRREVERSIBLE_APPROVAL_REQUIRED",
                    message: format!(
                        "IRREVERSIBLE mutation `{op_name}` requires a signed gap-approval-v2 ApprovalProof with Idempotency-Key (or delegate via librarian.agentChat for desktop human confirmation)"
                    ),
                    policy_id: Some("forbid-mutate-irreversible-or-unknown-unapproved".to_owned()),
                    operation: Some(op_name),
                });
                return Box::pin(async {
                    Err(NgcErrorInfo::new(
                        NgcErrorCode::PermissionDenied,
                        "missing required ApprovalProof",
                    ))
                });
            }
            return Box::pin(async { Ok(()) });
        };
        if ctx.idempotency_key.trim().is_empty() {
            record_peer_deny_reason(PeerDenyDetail {
                reason: "IDEMPOTENCY_KEY_REQUIRED",
                message: "idempotency_key is required for approved peer mutations".to_owned(),
                policy_id: None,
                operation: Some(req.operation.clone()),
            });
            return Box::pin(async {
                Err(NgcErrorInfo::new(
                    NgcErrorCode::PermissionDenied,
                    "idempotency_key is required for approved peer mutations",
                ))
            });
        }
        let is_self_or_delegator = (!peer.subject.is_empty() && proof.decided_by == peer.subject)
            || peer
                .delegation_chain
                .iter()
                .any(|actor| actor == &proof.decided_by);
        if is_self_or_delegator {
            record_peer_deny_reason(PeerDenyDetail {
                reason: "SELF_APPROVAL_FORBIDDEN",
                message: "self-approval forbidden (INV-04): approver cannot be requester or delegator"
                    .to_owned(),
                policy_id: Some("INV-04".to_owned()),
                operation: Some(req.operation.clone()),
            });
            return Box::pin(async {
                Err(NgcErrorInfo::new(
                    NgcErrorCode::PermissionDenied,
                    "self-approval forbidden (INV-04)",
                ))
            });
        }

        let args_map = match req
            .arguments
            .as_ref()
            .map(prost_struct_to_json_map_strict)
            .transpose()
        {
            Ok(Some(_)) => prost_struct_to_map(req.arguments.as_ref()),
            Ok(None) => JsonMap::new(),
            Err(info) => return Box::pin(async move { Err(info) }),
        };
        let args_val = JsonValue::Object(args_map);
        let snap = pinned_snapshot(ctx, &self.engine);
        let resolved = resolve_peer_operation(&snap, &req.operation);
        let canon_op = resolved
            .as_ref()
            .map(|(_, _, od)| od.id.as_str().to_owned());
        let target_branch = resolved
            .as_ref()
            .map(|(_, bd, _)| bd.id.as_str().to_owned())
            .or_else(|| req.operation.split_once('.').map(|(b, _)| b.to_owned()))
            .unwrap_or_else(|| "peer".to_owned());
        let expected_tenant = if !ctx.tenant_id.is_empty() {
            ctx.tenant_id.as_str()
        } else {
            peer.tenant_id.as_str()
        };
        let now_ts = SystemClock.now_timestamp();

        let vk = &self.engine.stores().approval_verifying_key;
        let replay_guard = (!req.dry_run).then_some(&*self.replay_guard);

        let verified = match canon_op.as_deref() {
            Some(qualified) if qualified != req.operation => {
                let qualified_hash = canonical_args_hash(qualified, &args_val);
                if verify_approval_proof_v2(
                    vk,
                    proof,
                    expected_tenant,
                    &target_branch,
                    qualified,
                    qualified_hash,
                    &ctx.idempotency_key,
                    now_ts,
                    DEFAULT_MAX_APPROVAL_TTL_MS,
                    None,
                )
                .is_ok()
                {
                    verify_approval_proof_v2(
                        vk,
                        proof,
                        expected_tenant,
                        &target_branch,
                        qualified,
                        qualified_hash,
                        &ctx.idempotency_key,
                        now_ts,
                        DEFAULT_MAX_APPROVAL_TTL_MS,
                        replay_guard,
                    )
                } else {
                    let raw_hash = canonical_args_hash(&req.operation, &args_val);
                    verify_approval_proof_v2(
                        vk,
                        proof,
                        expected_tenant,
                        &target_branch,
                        &req.operation,
                        raw_hash,
                        &ctx.idempotency_key,
                        now_ts,
                        DEFAULT_MAX_APPROVAL_TTL_MS,
                        replay_guard,
                    )
                }
            }
            _ => {
                let op_name = canon_op.as_deref().unwrap_or(&req.operation);
                let args_hash = canonical_args_hash(op_name, &args_val);
                verify_approval_proof_v2(
                    vk,
                    proof,
                    expected_tenant,
                    &target_branch,
                    op_name,
                    args_hash,
                    &ctx.idempotency_key,
                    now_ts,
                    DEFAULT_MAX_APPROVAL_TTL_MS,
                    replay_guard,
                )
            }
        };

        let op_for_err = req.operation.clone();
        Box::pin(async move {
            verified.map_err(|_| {
                record_peer_deny_reason(PeerDenyDetail {
                    reason: "APPROVAL_PROOF_INVALID",
                    message: "invalid, expired, mismatched, or replayed gap-approval-v2 ApprovalProof"
                        .to_owned(),
                    policy_id: None,
                    operation: Some(op_for_err),
                });
                NgcErrorInfo::new(
                    NgcErrorCode::PermissionDenied,
                    "invalid, expired, mismatched, or replayed ApprovalProof",
                )
            })
        })
    }
}

/// Receipt hook recording compact peer receipts into `PEER_RECEIPT_SLOT` and `AuditLog` (`FED-011`).
#[derive(Clone)]
pub struct OmniPeerReceiptHook {
    engine: Arc<OmniGapEngine>,
    clock: Arc<dyn Clock>,
}

impl OmniPeerReceiptHook {
    /// Creates a receipt hook bound to `engine` and `clock`.
    #[must_use]
    pub fn new(engine: Arc<OmniGapEngine>, clock: Arc<dyn Clock>) -> Self {
        Self { engine, clock }
    }
}

impl fmt::Debug for OmniPeerReceiptHook {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OmniPeerReceiptHook")
            .finish_non_exhaustive()
    }
}

impl PeerReceiptHook for OmniPeerReceiptHook {
    fn record_receipt<'a>(
        &'a self,
        ctx: &'a InboundPeerContext,
        receipt: GapPeerReceipt,
    ) -> BoxFuture<'a, NgcResult<()>> {
        let _ = PEER_RECEIPT_SLOT.try_with(|slot| {
            if let Ok(mut guard) = slot.lock() {
                *guard = Some(receipt.clone());
            }
        });
        capture_outbound_peer_receipt(&receipt);
        let engine = Arc::clone(&self.engine);
        let clock = Arc::clone(&self.clock);
        let tenant_scope =
            TenantScope::new(TenantId::new(&ctx.tenant_id).unwrap_or_else(|_| omni_tenant_id()));
        let peer_id = ctx
            .peer
            .as_ref()
            .map_or_else(|| "peer".to_owned(), |p| p.subject.clone());
        let details_json = serde_json::to_string(&receipt).unwrap_or_else(|_| "{}".to_owned());

        Box::pin(async move {
            let entry = AuditEntry {
                ts: clock.now_timestamp(),
                actor_chain: vec![peer_id],
                action: "peer.rpc".to_owned(),
                resource: receipt.peer_spec_hash.clone(),
                decision: "ALLOW".to_owned(),
                details_json,
            };
            let _ = engine
                .stores()
                .audit
                .append_chain(&AuditChain::Tenant(tenant_scope), &entry);
            Ok(())
        })
    }
}

/// `NgcPeerBackend` bridging unified multi-branch `Describe`, single/batch/subgraph `Query`,
/// pipeline `Mutate`, `Subscribe`, and `TaskEngine` RPCs onto `OmniGapEngine`.
#[derive(Clone)]
pub struct OmniPeerBackend {
    engine: Arc<OmniGapEngine>,
    #[allow(dead_code)]
    handles: Arc<OmniRuntimeHandles>,
    clock: Arc<dyn Clock>,
}

impl OmniPeerBackend {
    /// Creates an [`NgcPeerBackend`] backed by `engine`, `handles`, and `clock`.
    #[must_use]
    pub fn new(
        engine: Arc<OmniGapEngine>,
        handles: Arc<OmniRuntimeHandles>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            engine,
            handles,
            clock,
        }
    }
}

impl fmt::Debug for OmniPeerBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OmniPeerBackend").finish_non_exhaustive()
    }
}

impl NgcPeerBackend for OmniPeerBackend {
    fn prepare_rpc_context(&self, ctx: &mut InboundPeerContext) {
        if ctx.pinned_snapshot.is_none() {
            ctx.pinned_snapshot = Some(Arc::new(self.engine.pin_snapshot()));
        }
    }

    fn current_snapshot_generation(&self) -> Option<u64> {
        Some(self.engine.pin_snapshot().generation)
    }

    fn pinned_snapshot_generation_for_ctx(&self, ctx: &InboundPeerContext) -> Option<u64> {
        Some(pinned_snapshot(ctx, &self.engine).generation)
    }

    fn operation_desc_hash(&self, operation: &str) -> Option<String> {
        let snap = self.engine.pin_snapshot();
        resolve_peer_operation(&snap, operation).map(|(_, _, od)| hex_encode(&od.desc_hash))
    }

    fn operation_desc_hash_for_ctx(
        &self,
        ctx: &InboundPeerContext,
        operation: &str,
    ) -> Option<String> {
        let snap = pinned_snapshot(ctx, &self.engine);
        resolve_peer_operation(&snap, operation).map(|(_, _, od)| hex_encode(&od.desc_hash))
    }

    fn canonical_operation_id_for_ctx(
        &self,
        ctx: &InboundPeerContext,
        operation: &str,
    ) -> Option<String> {
        let snap = pinned_snapshot(ctx, &self.engine);
        resolve_peer_operation(&snap, operation).map(|(_, _, od)| od.id.as_str().to_owned())
    }

    fn describe<'a>(
        &'a self,
        ctx: &'a InboundPeerContext,
        req: DescribeRequest,
    ) -> BoxFuture<'a, NgcResult<DescribeResponse>> {
        let engine = Arc::clone(&self.engine);
        let snap = pinned_snapshot(ctx, &engine);
        let ctx_clone = ctx.clone();
        Box::pin(async move {
            let tenant = ctx_clone
                .peer
                .as_ref()
                .and_then(|p| TenantId::new(&p.tenant_id).ok())
                .unwrap_or_else(omni_tenant_id);
            let mut effective_scopes = ctx_clone
                .peer
                .as_ref()
                .map(|p| filter_peer_scopes(&p.scopes))
                .unwrap_or_else(peer_default_scopes);
            effective_scopes.sort();
            effective_scopes.dedup();
            let peer_kind = ctx_clone
                .peer
                .as_ref()
                .filter(|p| !p.delegation_chain.is_empty())
                .map_or(PrincipalKind::Service, |_| PrincipalKind::Agent);
            let peer_id = ctx_clone
                .peer
                .as_ref()
                .map_or_else(|| "peer:federated".to_owned(), |p| p.subject.clone());
            let mut principal = Principal::new(peer_id, peer_kind, tenant.clone());
            principal.scopes = effective_scopes.iter().cloned().collect();
            let mut authz_ctx = AuthzContext::minimal(tenant);
            authz_ctx.tainted_dataflow = ctx_clone.tainted_dataflow;
            authz_ctx.risk_score = if ctx_clone.tainted_dataflow { 100 } else { 0 };
            authz_ctx.scopes.clone_from(&principal.scopes);
            let visibility = OmniVisibility::new(
                engine.policy(),
                Arc::clone(&snap),
                principal.clone(),
                authz_ctx.clone(),
            );
            let op_bitset = engine.visible_operation_bitset(
                &principal,
                AuthzAction::Discover,
                &authz_ctx,
            );

            let catalog_ops = engine.catalog_operation_descriptors();
            let mut ops = Vec::new();
            let mut visible_root_fields: HashSet<(String, String)> = HashSet::new();
            let mut visible_op_names: Vec<String> = Vec::new();

            for bd in snap.branches.values() {
                for op in &bd.operations {
                    let op_id = op.id.as_str();
                    let field_name = op.id.name();
                    let schema_field =
                        resolve_peer_schema_field(&snap, op_id, Some(bd), Some(op));
                    let classification =
                        derive_operation_classification(op_id, field_name, schema_field.as_ref());
                    if classification == "host:desktop" {
                        continue;
                    }
                    let root_ty = match op.kind {
                        OpKind::Query => "Query",
                        OpKind::Mutation => "Mutation",
                        OpKind::Subscription => "Subscription",
                        OpKind::Task => "",
                    };
                    let allowed_by_policy = if let Some((ref eq, ref bitset)) = op_bitset {
                        if let Some(&idx) = eq.op_index.get(op_id) {
                            bitset.is_allowed(idx)
                        } else if !root_ty.is_empty() {
                            visibility.can_see_field(root_ty, field_name)
                        } else {
                            true
                        }
                    } else if !root_ty.is_empty() {
                        visibility.can_see_field(root_ty, field_name)
                    } else {
                        true
                    };
                    if !allowed_by_policy {
                        continue;
                    }
                    if let Some((sf_root, sf_name, _)) = schema_field.as_ref() {
                        visible_root_fields.insert(((*sf_root).to_owned(), sf_name.clone()));
                    } else if !root_ty.is_empty() {
                        visible_root_fields.insert((root_ty.to_owned(), field_name.to_owned()));
                    }
                    visible_op_names.push(op_id.to_owned());

                    let comp = engine
                        .compensate_for_mutation(bd.id.as_str(), field_name)
                        .unwrap_or_default();
                    let cat_op = catalog_ops.get(op_id);
                    let description = cat_op
                        .map(|c| c.description.trim())
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("{:?} operation `{op_id}`", op.kind));
                    let examples: Vec<ProtoExample> = if let Some(c) =
                        cat_op.filter(|c| !c.examples.is_empty())
                    {
                        c.examples.clone()
                    } else {
                        op.examples
                            .iter()
                            .map(|ex| ProtoExample {
                                intent: ex.intent.clone(),
                                gapql: ex.query_snippet.clone().unwrap_or_default(),
                                negative: !ex.positive,
                            })
                            .collect()
                    };
                    let key_fields = cat_op
                        .map(|c| c.key_fields.clone())
                        .unwrap_or_default();
                    let pagination = cat_op.map_or(0, |c| c.pagination);

                    let mut annotations = cat_op
                        .map(|c| c.annotations.clone())
                        .unwrap_or_default();
                    let requires_approval =
                        peer_op_requires_approval(op_id, field_name, op.side_effect.level);
                    let required_scope = peer_required_scope_for_op(
                        bd.id.as_str(),
                        op_id,
                        field_name,
                        op.side_effect.level,
                    );
                    let trust_label = match bd.trust {
                        TrustTier::T0 => "T0",
                        TrustTier::T1 => "T1",
                        TrustTier::T2 => "T2",
                    };
                    annotations.insert(ANN_PEER_SUBGRAPH_QUERY.to_owned(), "true".to_owned());
                    annotations.insert("synopsis".to_owned(), description.clone());
                    annotations.insert("branch".to_owned(), bd.id.as_str().to_owned());
                    annotations.insert("trust_tier".to_owned(), trust_label.to_owned());
                    annotations.insert("required_scope".to_owned(), required_scope.to_owned());
                    annotations.insert(
                        "approval_required".to_owned(),
                        if requires_approval { "true" } else { "false" }.to_owned(),
                    );
                    if requires_approval {
                        annotations
                            .insert("approval_gate".to_owned(), "gap-approval-v2".to_owned());
                        annotations.insert(
                            "approval_note".to_owned(),
                            "Requires Ed25519 gap-approval-v2 ApprovalProof + Idempotency-Key on direct Mutate, or delegate via librarian.agentChat for Desktop UI confirmation."
                                .to_owned(),
                        );
                    }
                    if op.kind == OpKind::Mutation {
                        annotations.insert(
                            "tainted_dataflow_requires_approval".to_owned(),
                            "true".to_owned(),
                        );
                    }

                    ops.push(ProtoOperationDescriptor {
                        name: op_id.to_owned(),
                        kind: match op.kind {
                            OpKind::Query => ProtoOpKind::Query as i32,
                            OpKind::Mutation => ProtoOpKind::Mutation as i32,
                            OpKind::Subscription => ProtoOpKind::Subscription as i32,
                            OpKind::Task => ProtoOpKind::Task as i32,
                        },
                        description,
                        side_effect_hint: match op.side_effect.level {
                            SideEffectLevel::None => 1,
                            SideEffectLevel::Reversible => 2,
                            SideEffectLevel::Irreversible => 3,
                            SideEffectLevel::Unknown => 0,
                        },
                        idempotent_hint: op.idempotent,
                        supports_dry_run: bd.capabilities.dry_run,
                        compensation_operation: comp,
                        examples,
                        cost_weight: op.cost.weight,
                        pagination,
                        key_fields,
                        annotations,
                        ..ProtoOperationDescriptor::default()
                    });
                }
            }

            visible_op_names.sort();
            let mut hash_input = Vec::new();
            hash_input.extend_from_slice(&snap.branch_set_hash);
            hash_input.extend_from_slice(b"|describe-v2|");
            hash_input.extend_from_slice(effective_scopes.join(",").as_bytes());
            hash_input.extend_from_slice(b"|");
            hash_input.extend_from_slice(visible_op_names.join(",").as_bytes());
            let spec_hash = hex_encode(&blake3_hash(&hash_input));
            if !req.known_spec_hash.trim().is_empty() && req.known_spec_hash == spec_hash {
                return Ok(DescribeResponse {
                    not_modified: true,
                    description: None,
                });
            }

            const RESERVED_PEER_DIRECTIVES: &[&str] = &[
                "skip",
                "include",
                "deprecated",
                "specifiedBy",
                "oneOf",
                "branch",
                "capabilityGroup",
                "key",
                "join",
                "sideEffect",
                "compensate",
                "auth",
                "cost",
                "provenance",
                "temporal",
                "pii",
                "budget",
                "dryRun",
                "format",
                "defer",
                "stream",
            ];

            let mut filtered_schema = (*snap.schema).clone();
            filtered_schema.directive_definitions.retain(|name, _| {
                let dname = name.as_str();
                !dname.starts_with("__") && !RESERVED_PEER_DIRECTIVES.contains(&dname)
            });
            filtered_schema.types.retain(|name, _| {
                let tname = name.as_str();
                !tname.starts_with("__") && !gap_core::ids::is_reserved_builtin_type(tname)
            });
            let mut empty_roots: Vec<&'static str> = Vec::new();
            for root_ty in ["Query", "Mutation", "Subscription"] {
                if let Some(ExtendedType::Object(obj_node)) = filtered_schema.types.get_mut(root_ty)
                {
                    let obj = obj_node.make_mut();
                    obj.fields.retain(|name, _| {
                        let fname = name.as_str();
                        fname != "gap"
                            && !fname.starts_with("__")
                            && visible_root_fields
                                .contains(&(root_ty.to_owned(), fname.to_owned()))
                    });
                    if root_ty != "Query" && obj.fields.is_empty() {
                        empty_roots.push(root_ty);
                    }
                }
            }
            for root_ty in empty_roots {
                filtered_schema.types.shift_remove(root_ty);
                let sdef = filtered_schema.schema_definition.make_mut();
                if root_ty == "Mutation" {
                    sdef.mutation = None;
                } else if root_ty == "Subscription" {
                    sdef.subscription = None;
                }
            }

            Ok(DescribeResponse {
                not_modified: false,
                description: Some(ConnectorDescription {
                    connector_id: OMNI_NODE_ID.to_owned(),
                    connector_version: env!("CARGO_PKG_VERSION").to_owned(),
                    ngc_version: gap_proto::NGC_WIRE_VERSION.to_owned(),
                    protocol: Protocol::Custom as i32,
                    spec_hash,
                    capabilities: Some(Capabilities {
                        foreach_batch: true,
                        subscribe: true,
                        tasks: true,
                        dry_run: true,
                        idempotency: true,
                        sketch: false,
                        explain: false,
                        ..Capabilities::default()
                    }),
                    limits: Some(crate::connectors::default_limits()),
                    schema_sdl: filtered_schema.to_string(),
                    operations: ops,
                    meta: Some(MetaSummary {
                        node_categories: engine.catalog_node_categories(),
                        edge_predicates: vec!["track".to_owned(), "tracks".to_owned()],
                        synopsis_hint: "Omni Music GAP v2.0.1 hub: library, EQ/audio, sync, listening rooms, media search/download, AI librarian, and system controls.".to_owned(),
                    }),
                    auth: Some(AuthRequirements {
                        scopes: effective_scopes,
                        needs_end_user_delegation: false,
                        resource_indicator: OMNI_NODE_ID.to_owned(),
                    }),
                }),
            })
        })
    }

    fn execute_query_single<'a>(
        &'a self,
        ctx: &'a InboundPeerContext,
        mut req: QueryRequest,
    ) -> BoxFuture<'a, NgcResult<BoxStream<QueryResponse>>> {
        let engine = Arc::clone(&self.engine);
        let snap = pinned_snapshot(ctx, &engine);
        let op = req.operation.clone();
        let ctx_clone = ctx.clone();

        Box::pin(async move {
            validate_embedding_space_struct(
                ctx_clone.embedding_space.as_deref(),
                req.arguments.as_ref(),
            )?;
            let Some((uid, _, od)) = resolve_peer_operation(&snap, &op) else {
                return Err(NgcErrorInfo::new(
                    NgcErrorCode::NotFound,
                    format!("peer operation `{op}` not found"),
                ));
            };
            check_peer_branch_usable(&snap, uid)?;
            if let Some(ref st) = req.arguments {
                let normalized = prost_struct_to_map(Some(st));
                req.arguments = Some(json_map_to_prost_struct(&normalized));
            }
            req.operation = od.id.name().to_owned();
            req.ctx = Some(ctx_clone.forwarded_ctx.clone());
            let selection = req.selection.clone();

            let perm = ctx_clone
                .peer
                .as_ref()
                .map_or("read", |p| derive_permission_from_scopes(&p.scopes));
            let caller = peer_caller_ctx(&ctx_clone, perm);
            let scope = call_scope_from_peer_ctx(&ctx_clone);
            let registry = engine.registry();

            let stream = scope_caller_ctx(caller, async move {
                registry
                    .open_query(&uid, req, scope)
                    .await
                    .map_err(branch_query_err_to_ngc)
            })
            .await?;
            let hydrated = hydrate_peer_joins_on_stream(
                stream,
                Arc::clone(&snap),
                Arc::clone(&engine),
                ctx_clone,
                od.id.name().to_owned(),
                selection.clone(),
            )
            .await?;
            Ok(apply_selection_to_query_stream(hydrated, selection))
        })
    }

    fn execute_query_batch<'a>(
        &'a self,
        ctx: &'a InboundPeerContext,
        operation: &'a str,
        base_req: &'a QueryRequest,
        inputs: Vec<JsonMap<String, JsonValue>>,
    ) -> BoxFuture<'a, NgcResult<PeerBatchQueryResult>> {
        let engine = Arc::clone(&self.engine);
        let snap = pinned_snapshot(ctx, &engine);
        let op = operation.to_owned();
        let mut req = base_req.clone();
        let ctx_clone = ctx.clone();

        Box::pin(async move {
            if inputs.is_empty() {
                validate_embedding_space_struct(
                    ctx_clone.embedding_space.as_deref(),
                    req.arguments.as_ref(),
                )?;
            } else {
                let base_args_map = req
                    .arguments
                    .as_ref()
                    .map(prost_struct_to_json_map_strict)
                    .transpose()?
                    .unwrap_or_default();
                for item in &inputs {
                    if let JsonValue::Object(resolved_map) = resolve_peer_placeholders_with_vars(
                        &JsonValue::Object(base_args_map.clone()),
                        item,
                    ) {
                        validate_embedding_space_args_map(
                            ctx_clone.embedding_space.as_deref(),
                            &resolved_map,
                        )?;
                    }
                    validate_embedding_space_args_map(ctx_clone.embedding_space.as_deref(), item)?;
                }
            }

            let Some((uid, _, od)) = resolve_peer_operation(&snap, &op) else {
                return Err(NgcErrorInfo::new(
                    NgcErrorCode::NotFound,
                    format!("peer operation `{op}` not found"),
                ));
            };
            check_peer_branch_usable(&snap, uid)?;

            if let Some(ref st) = req.arguments {
                let normalized = prost_struct_to_map(Some(st));
                req.arguments = Some(json_map_to_prost_struct(&normalized));
            }
            req.operation = od.id.name().to_owned();
            req.ctx = Some(ctx_clone.forwarded_ctx.clone());
            let selection = req.selection.clone();
            req.foreach = inputs
                .iter()
                .enumerate()
                .map(|(i, m)| gap_proto::ngc::v1::VariableSet {
                    index: u32::try_from(i).unwrap_or(u32::MAX),
                    values: Some(json_map_to_prost_struct(m)),
                })
                .collect();

            let perm = ctx_clone
                .peer
                .as_ref()
                .map_or("read", |p| derive_permission_from_scopes(&p.scopes));
            let caller = peer_caller_ctx(&ctx_clone, perm);
            let scope = call_scope_from_peer_ctx(&ctx_clone);
            let registry = engine.registry();

            let raw_stream = scope_caller_ctx(caller, async move {
                registry
                    .open_query(&uid, req, scope)
                    .await
                    .map_err(branch_query_err_to_ngc)
            })
            .await?;
            let hydrated_stream = hydrate_peer_joins_on_stream(
                raw_stream,
                Arc::clone(&snap),
                Arc::clone(&engine),
                ctx_clone,
                od.id.name().to_owned(),
                selection.clone(),
            )
            .await?;
            let stream = apply_selection_to_query_stream(hydrated_stream, selection);

            let collected = ForeachCollector::new(inputs.len())
                .collect_stream(stream)
                .await?;
            let truncated = collected.is_truncated();
            let upstream_calls = collected.complete.upstream_calls.max(1);
            Ok(PeerBatchQueryResult {
                per_input_rows: collected.slots,
                upstream_calls,
                truncated,
            })
        })
    }

    fn execute_subgraph_query<'a>(
        &'a self,
        ctx: &'a InboundPeerContext,
        req: QueryRequest,
    ) -> BoxFuture<'a, NgcResult<BoxStream<QueryResponse>>> {
        let engine = Arc::clone(&self.engine);
        let snap = pinned_snapshot(ctx, &engine);
        let ctx_clone = ctx.clone();

        Box::pin(async move {
            let Some(ref raw_args) = req.arguments else {
                return Err(NgcErrorInfo::new(
                    NgcErrorCode::InvalidArgument,
                    "gap.peer.subgraph_query requires arguments.subqueries",
                ));
            };
            let _ = prost_struct_to_json_map_strict(raw_args)?;
            let args_map = prost_struct_to_map(Some(raw_args));
            let Some(JsonValue::Array(raw_subqueries)) = args_map.get("subqueries") else {
                return Err(NgcErrorInfo::new(
                    NgcErrorCode::InvalidArgument,
                    "gap.peer.subgraph_query `subqueries` must be a non-empty array",
                ));
            };
            if raw_subqueries.is_empty() {
                return Err(NgcErrorInfo::new(
                    NgcErrorCode::InvalidArgument,
                    "gap.peer.subgraph_query `subqueries` must not be empty",
                ));
            }

            let mut parsed_subqueries: Vec<(
                String,
                JsonMap<String, JsonValue>,
                Option<ProtoSelection>,
            )> = Vec::with_capacity(raw_subqueries.len());
            for (idx, item) in raw_subqueries.iter().enumerate() {
                let Some(obj) = item.as_object() else {
                    return Err(NgcErrorInfo::new(
                        NgcErrorCode::InvalidArgument,
                        format!("subqueries[{idx}] must be an object"),
                    ));
                };
                let Some(op_str) = obj
                    .get("operation")
                    .and_then(JsonValue::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return Err(NgcErrorInfo::new(
                        NgcErrorCode::InvalidArgument,
                        format!("subqueries[{idx}].operation must be a non-empty string"),
                    ));
                };
                if op_str == ANN_PEER_SUBGRAPH_QUERY {
                    return Err(NgcErrorInfo::new(
                        NgcErrorCode::InvalidArgument,
                        "nested gap.peer.subgraph_query is not allowed",
                    ));
                }
                let sub_args = match obj.get("arguments") {
                    None | Some(JsonValue::Null) => JsonMap::new(),
                    Some(JsonValue::Object(m)) => m.clone(),
                    Some(_) => {
                        return Err(NgcErrorInfo::new(
                            NgcErrorCode::InvalidArgument,
                            format!("subqueries[{idx}].arguments must be an object"),
                        ));
                    }
                };
                let sub_sel = parse_json_selection(obj.get("selection"));
                validate_embedding_space_args_map(ctx_clone.embedding_space.as_deref(), &sub_args)?;
                parsed_subqueries.push((op_str.to_owned(), sub_args, sub_sel));
            }

            let started = Instant::now();
            let registry = engine.registry();
            let perm = ctx_clone
                .peer
                .as_ref()
                .map_or("read", |p| derive_permission_from_scopes(&p.scopes));
            let base_caller = peer_caller_ctx(&ctx_clone, perm);

            let futs = parsed_subqueries.into_iter().enumerate().map(
                |(idx, (op_str, sub_args, sub_sel))| {
                    let snap_c = Arc::clone(&snap);
                    let engine_c = Arc::clone(&engine);
                    let reg_c = Arc::clone(&registry);
                    let ctx_c = ctx_clone.clone();
                    let caller_c = base_caller.clone();
                    let base_ctx = Some(ctx_clone.forwarded_ctx.clone());
                    let scope = call_scope_from_peer_ctx(&ctx_clone);
                    let as_of = req.as_of.clone();
                    let effective_sel = sub_sel.or_else(|| req.selection.clone());
                    async move {
                        let foreach_index = u32::try_from(idx).unwrap_or(u32::MAX);
                        let make_err_chunk = |info: &NgcErrorInfo| -> QueryResponse {
                            QueryResponse {
                                chunk: Some(query_response::Chunk::Rows(RowSetChunk {
                                    foreach_index,
                                    rows: Vec::new(),
                                    last_for_index: true,
                                    error: Some(gap_ngc_sdk::error::ngc_error_to_proto(info)),
                                })),
                            }
                        };

                        let Some((uid, _, od)) = resolve_peer_operation(&snap_c, &op_str) else {
                            return (
                                vec![make_err_chunk(&NgcErrorInfo::new(
                                    NgcErrorCode::NotFound,
                                    format!("peer operation `{op_str}` not found"),
                                ))],
                                false,
                                0_u64,
                                0_u32,
                            );
                        };
                        if let Err(info) = check_peer_branch_usable(&snap_c, uid) {
                            return (vec![make_err_chunk(&info)], false, 0_u64, 0_u32);
                        }
                        let op_name = od.id.name().to_owned();
                        let sub_req = QueryRequest {
                            ctx: base_ctx,
                            operation: op_name.clone(),
                            arguments: Some(json_map_to_prost_struct(&sub_args)),
                            selection: effective_sel.clone(),
                            predicate: None,
                            order_by: Vec::new(),
                            page: None,
                            foreach: Vec::new(),
                            as_of,
                        };

                        let open_res = scope_caller_ctx(caller_c, async move {
                            reg_c.open_query(&uid, sub_req, scope).await
                        })
                        .await;
                        let raw_sub_stream = match open_res {
                            Ok(s) => s,
                            Err(err) => {
                                let info = branch_query_err_to_ngc(err);
                                return (vec![make_err_chunk(&info)], false, 0_u64, 1_u32);
                            }
                        };
                        let hydrated_sub_stream = match hydrate_peer_joins_on_stream(
                            raw_sub_stream,
                            snap_c,
                            engine_c,
                            ctx_c,
                            op_name,
                            effective_sel.clone(),
                        )
                        .await
                        {
                            Ok(s) => s,
                            Err(info) => {
                                return (vec![make_err_chunk(&info)], false, 0_u64, 1_u32);
                            }
                        };
                        let sub_stream =
                            apply_selection_to_query_stream(hydrated_sub_stream, effective_sel);

                        match ForeachCollector::new(1).collect_stream(sub_stream).await {
                            Ok(collected) => {
                                let truncated = collected.is_truncated();
                                let upstream_calls = collected.complete.upstream_calls.max(1);
                                match collected.slots.into_iter().next() {
                                    Some(Ok(rows)) => {
                                        let rows_total =
                                            u64::try_from(rows.len()).unwrap_or(u64::MAX);
                                        let out_chunk = QueryResponse {
                                            chunk: Some(query_response::Chunk::Rows(RowSetChunk {
                                                foreach_index,
                                                rows,
                                                last_for_index: true,
                                                error: None,
                                            })),
                                        };
                                        (vec![out_chunk], truncated, rows_total, upstream_calls)
                                    }
                                    Some(Err(info)) => (
                                        vec![make_err_chunk(&info)],
                                        truncated,
                                        0_u64,
                                        upstream_calls,
                                    ),
                                    None => (
                                        vec![make_err_chunk(&NgcErrorInfo::new(
                                            NgcErrorCode::Internal,
                                            "subgraph query collector produced no slot",
                                        ))],
                                        true,
                                        0_u64,
                                        upstream_calls,
                                    ),
                                }
                            }
                            Err(info) => (vec![make_err_chunk(&info)], false, 0_u64, 1_u32),
                        }
                    }
                },
            );

            let per_sub = join_all(futs).await;
            let mut items: Vec<NgcResult<QueryResponse>> = Vec::new();
            let mut any_truncated = false;
            let mut total_rows = 0_u64;
            let mut total_calls = 0_u32;
            for (chunks, trunc, rcount, ucalls) in per_sub {
                any_truncated |= trunc;
                total_rows = total_rows.saturating_add(rcount);
                total_calls = total_calls.saturating_add(ucalls);
                for ch in chunks {
                    items.push(Ok(ch));
                }
            }
            items.push(Ok(QueryResponse {
                chunk: Some(query_response::Chunk::Complete(Complete {
                    truncated: any_truncated,
                    rows_total: total_rows,
                    upstream_calls: total_calls,
                    latency_us: u32::try_from(started.elapsed().as_micros()).unwrap_or(u32::MAX),
                    next_cursor: String::new(),
                })),
            }));
            Ok(Box::pin(futures_util::stream::iter(items)) as BoxStream<QueryResponse>)
        })
    }

    fn mutate<'a>(
        &'a self,
        ctx: &'a InboundPeerContext,
        req: MutateRequest,
    ) -> BoxFuture<'a, NgcResult<MutateResponse>> {
        let engine = Arc::clone(&self.engine);
        let snap = pinned_snapshot(ctx, &engine);
        let ctx_clone = ctx.clone();

        Box::pin(async move {
            validate_embedding_space_struct(
                ctx_clone.embedding_space.as_deref(),
                req.arguments.as_ref(),
            )?;
            let Some((uid, bd, od)) = resolve_peer_operation(&snap, &req.operation) else {
                return Err(NgcErrorInfo::new(
                    NgcErrorCode::NotFound,
                    format!("peer mutation `{}` not found", req.operation),
                ));
            };
            check_peer_branch_usable(&snap, uid)?;
            if od.kind != OpKind::Mutation {
                return Err(NgcErrorInfo::new(
                    NgcErrorCode::InvalidArgument,
                    format!("operation `{}` is not a mutation", od.id.as_str()),
                ));
            }

            let branch_id = bd.id.as_str();
            let op_name = od.id.name();
            let qualified_op = od.id.as_str().to_owned();
            let schema_field = resolve_peer_schema_field(&snap, &qualified_op, Some(bd), Some(od));
            let classification =
                derive_operation_classification(&qualified_op, op_name, schema_field.as_ref());
            if classification == "host:desktop" {
                return Err(forbidden_error());
            }

            if let Some(ref st) = req.arguments {
                let _ = prost_struct_to_json_map_strict(st)?;
            }
            let args_map = prost_struct_to_map(req.arguments.as_ref());
            let args_json = JsonValue::Object(args_map);

            let perm = ctx_clone
                .peer
                .as_ref()
                .map_or("write", |p| derive_permission_from_scopes(&p.scopes));
            let caller = peer_caller_ctx(&ctx_clone, perm);
            let tenant = omni_tenant_id();
            let tenant_scope = TenantScope::new(tenant.clone());
            let effective_scopes = ctx_clone
                .peer
                .as_ref()
                .map(|p| filter_peer_scopes(&p.scopes))
                .unwrap_or_else(peer_default_scopes);
            let peer_kind = ctx_clone
                .peer
                .as_ref()
                .filter(|p| !p.delegation_chain.is_empty())
                .map_or(PrincipalKind::Service, |_| PrincipalKind::Agent);
            let peer_id = ctx_clone
                .peer
                .as_ref()
                .map_or_else(|| "peer:federated".to_owned(), |p| p.subject.clone());
            if is_reserved_local_principal_id(&peer_id)
                || ctx_clone.peer.as_ref().is_some_and(|p| {
                    p.delegation_chain
                        .iter()
                        .any(|actor| is_reserved_local_principal_id(actor))
                })
            {
                return Err(forbidden_error());
            }
            let mut principal = Principal::new(peer_id, peer_kind, tenant.clone());
            principal.scopes = effective_scopes.iter().cloned().collect();

            let delegators: Vec<Principal> = ctx_clone
                .peer
                .as_ref()
                .map(|p| p.delegation_chain.as_slice())
                .unwrap_or(&[])
                .iter()
                .map(|actor_id| {
                    let dk = if actor_id.starts_with("svc:") || actor_id.starts_with("spiffe://") {
                        PrincipalKind::Service
                    } else {
                        PrincipalKind::Agent
                    };
                    let mut d = Principal::new(actor_id.clone(), dk, tenant.clone());
                    d.scopes.clone_from(&principal.scopes);
                    d
                })
                .collect();

            let idem_key = Some(ctx_clone.idempotency_key.trim())
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    req.ctx
                        .as_ref()
                        .map(|c| c.idempotency_key.trim())
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                });

            let mut authz_ctx = AuthzContext::minimal(tenant.clone());
            authz_ctx.tainted_dataflow = ctx_clone.tainted_dataflow;
            authz_ctx.risk_score = if ctx_clone.tainted_dataflow { 100 } else { 0 };
            authz_ctx.hop =
                i64::from(u8::try_from(ctx_clone.forwarded_ctx.hop_count).unwrap_or(u8::MAX));
            authz_ctx.scopes.clone_from(&principal.scopes);

            if let Some(ref proof) = req.approval {
                let effective_key = idem_key.as_deref().unwrap_or("");
                let vk = &engine.stores().approval_verifying_key;
                let now_ts = SystemClock.now_timestamp();
                let qualified_hash = canonical_args_hash(&qualified_op, &args_json);
                let raw_hash = canonical_args_hash(&req.operation, &args_json);
                let valid = verify_approval_proof_v2(
                    vk,
                    proof,
                    tenant.as_str(),
                    branch_id,
                    &qualified_op,
                    qualified_hash,
                    effective_key,
                    now_ts,
                    DEFAULT_MAX_APPROVAL_TTL_MS,
                    None,
                )
                .is_ok()
                    || verify_approval_proof_v2(
                        vk,
                        proof,
                        tenant.as_str(),
                        branch_id,
                        &req.operation,
                        raw_hash,
                        effective_key,
                        now_ts,
                        DEFAULT_MAX_APPROVAL_TTL_MS,
                        None,
                    )
                    .is_ok();
                if valid {
                    authz_ctx.approved = true;
                    authz_ctx.approver_is_different = proof.decided_by != principal.id;
                }
            }

            let mut resource = ResourceAttributes::operation(
                &qualified_op,
                tenant,
                branch_id,
                bd.trust,
                od.side_effect.level,
            );
            resource.status = bd.status;
            resource.group = od.group.to_string();
            resource.classification = classification;

            let mutator = engine
                .mutator_for_branch(branch_id)
                .map_err(NgcErrorInfo::from)?;
            let compensate_operation = engine.compensate_for_mutation(branch_id, op_name);
            let pipeline = engine.mutation_pipeline();
            let auto_approve = engine.auto_approve_policy();
            let deadline_ms = remaining_deadline_ms(ctx_clone.forwarded_ctx.deadline_unix_ms);

            let exec_req = MutationExecutionRequest {
                tenant_scope,
                request_id: format!("{}:{op_name}", ctx_clone.request_id),
                principal,
                delegators,
                resource,
                authz_context: authz_ctx,
                target_branch: branch_id.to_owned(),
                operation: qualified_op,
                arguments: args_json,
                side_effect: od.side_effect.level,
                compensate_operation,
                connector_supports_idempotency: bd.capabilities.idempotency,
                connector_supports_dry_run: bd.capabilities.dry_run,
                dry_run: req.dry_run,
                four_eyes: false,
                idempotency_key: idem_key,
                approval_proof: req.approval,
                approval_claim: None,
                is_compensation: false,
                auto_approve_policies: Some(auto_approve),
                remaining_cost_units: Some(ctx_clone.forwarded_ctx.remaining_cost_units),
                deadline_ms,
                cancel: CancellationToken::new(),
            };

            let outcome = scope_caller_ctx(caller, async move {
                pipeline.execute(exec_req, mutator.as_ref()).await
            })
            .await
            .map_err(NgcErrorInfo::from)?;

            match outcome {
                MutationExecutionResult::Applied {
                    result,
                    was_replayed,
                    compensation_token,
                    ..
                } => {
                    engine.invalidate_response_cache_branch(&bd.id);
                    Ok(MutateResponse {
                        result: Some(json_value_to_prost_struct(&result)),
                        outcome: MutationOutcome::OutcomeApplied as i32,
                        was_replayed,
                        compensation_token: compensation_token.unwrap_or_default(),
                        error: None,
                        dry_run_report: None,
                    })
                }
                MutationExecutionResult::DryRun { dry_run_report, .. } => Ok(MutateResponse {
                    result: None,
                    outcome: MutationOutcome::OutcomeDryRun as i32,
                    was_replayed: false,
                    compensation_token: String::new(),
                    error: None,
                    dry_run_report: Some(json_value_to_prost_struct(&dry_run_report)),
                }),
                MutationExecutionResult::ApprovalRequired { pending } => Err(NgcErrorInfo::new(
                    NgcErrorCode::PermissionDenied,
                    format!(
                        "approval required for `{}` (taskId={}, approvalId={})",
                        pending.operation, pending.task_id, pending.approval_id
                    ),
                )),
                MutationExecutionResult::ApprovalDeferred => Err(NgcErrorInfo::new(
                    NgcErrorCode::PermissionDenied,
                    "mutation requires human approval",
                )),
            }
        })
    }

    fn subscribe<'a>(
        &'a self,
        ctx: &'a InboundPeerContext,
        mut req: SubscribeRequest,
    ) -> BoxFuture<'a, NgcResult<BoxStream<Event>>> {
        let engine = Arc::clone(&self.engine);
        let snap = pinned_snapshot(ctx, &engine);
        let op = req.operation.clone();
        let ctx_clone = ctx.clone();

        Box::pin(async move {
            validate_embedding_space_struct(
                ctx_clone.embedding_space.as_deref(),
                req.arguments.as_ref(),
            )?;
            let Some((uid, _, od)) = resolve_peer_operation(&snap, &op) else {
                return Err(NgcErrorInfo::new(
                    NgcErrorCode::NotFound,
                    format!("peer subscription `{op}` not found"),
                ));
            };
            check_peer_branch_usable(&snap, uid)?;
            if od.kind != OpKind::Subscription {
                return Err(NgcErrorInfo::new(
                    NgcErrorCode::InvalidArgument,
                    format!("operation `{}` is not a subscription", od.id.as_str()),
                ));
            }
            if let Some(ref st) = req.arguments {
                let normalized = prost_struct_to_map(Some(st));
                req.arguments = Some(json_map_to_prost_struct(&normalized));
            }
            req.operation = od.id.name().to_owned();
            req.ctx = Some(ctx_clone.forwarded_ctx.clone());

            let perm = ctx_clone
                .peer
                .as_ref()
                .map_or("read", |p| derive_permission_from_scopes(&p.scopes));
            let caller = peer_caller_ctx(&ctx_clone, perm);
            let scope = call_scope_from_peer_ctx(&ctx_clone);
            let registry = engine.registry();

            scope_caller_ctx(caller, async move {
                registry
                    .open_subscribe(&uid, req, scope)
                    .await
                    .map_err(branch_query_err_to_ngc)
            })
            .await
        })
    }

    fn start_task<'a>(
        &'a self,
        ctx: &'a InboundPeerContext,
        req: StartTaskRequest,
    ) -> BoxFuture<'a, NgcResult<ProtoTaskStatus>> {
        let engine = Arc::clone(&self.engine);
        let snap = pinned_snapshot(ctx, &engine);
        let ctx_clone = ctx.clone();

        Box::pin(async move {
            let task_engine = engine.task_engine().map_err(NgcErrorInfo::from)?;
            let msg_map = if let Some(ref st) = req.message {
                let _ = prost_struct_to_json_map_strict(st)?;
                prost_struct_to_map(Some(st))
            } else {
                JsonMap::new()
            };

            let (step_kind, compensate_op) = if let Some(doc) =
                msg_map.get("gapql").and_then(JsonValue::as_str)
            {
                let vars = msg_map.get("variables").cloned().unwrap_or(JsonValue::Null);
                (
                    TaskStepKind::Gapql {
                        document: doc.to_owned(),
                        variables: vars,
                    },
                    None,
                )
            } else if let Some((_, bd, od)) = resolve_peer_operation(&snap, &req.operation) {
                let comp = engine.compensate_for_mutation(bd.id.as_str(), od.id.name());
                let step = build_peer_task_step(&snap, bd, od, &msg_map);
                (step, comp)
            } else if let Some(inner_op) = msg_map.get("operation").and_then(JsonValue::as_str) {
                let Some((_, bd, od)) = resolve_peer_operation(&snap, inner_op) else {
                    return Err(NgcErrorInfo::new(
                        NgcErrorCode::NotFound,
                        format!("peer task operation `{inner_op}` not found"),
                    ));
                };
                let comp = engine.compensate_for_mutation(bd.id.as_str(), od.id.name());
                let vars_map = msg_map
                    .get("variables")
                    .and_then(JsonValue::as_object)
                    .cloned()
                    .unwrap_or_default();
                let step = build_peer_task_step(&snap, bd, od, &vars_map);
                (step, comp)
            } else {
                return Err(NgcErrorInfo::new(
                    NgcErrorCode::NotFound,
                    format!("peer task operation `{}` not found", req.operation),
                ));
            };

            let perm = ctx_clone
                .peer
                .as_ref()
                .map_or("write", |p| derive_permission_from_scopes(&p.scopes));
            let caller = peer_caller_ctx(&ctx_clone, perm);
            let req_ctx = build_peer_request_context(&engine, &ctx_clone, &caller);

            let idem_key = Some(ctx_clone.idempotency_key.trim())
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let input = SubmitTaskInput {
                context_id: (!req.context_id.trim().is_empty()).then_some(req.context_id),
                goal: Some(req.operation),
                strategy: TaskStrategy::Single,
                steps: vec![TaskStepSpec {
                    id: "step_1".to_owned(),
                    depends_on: Vec::new(),
                    kind: step_kind,
                    bindings: Vec::new(),
                    compensate_operation: compensate_op,
                    resumable: false,
                    idempotency_key: idem_key.clone(),
                    connector_replay_safe: true,
                }],
                deadline_ms: None,
                idempotency_key: idem_key,
                saga: false,
            };

            let view = scope_caller_ctx(caller, async move {
                task_engine.gap_submit_task(&req_ctx, input)
            })
            .await
            .map_err(NgcErrorInfo::from)?;
            Ok(task_view_to_proto(&view))
        })
    }

    fn get_task<'a>(
        &'a self,
        ctx: &'a InboundPeerContext,
        req: GetTaskRequest,
    ) -> BoxFuture<'a, NgcResult<ProtoTaskStatus>> {
        let engine = Arc::clone(&self.engine);
        let ctx_clone = ctx.clone();

        Box::pin(async move {
            let task_id = TaskId::parse(req.task_id.trim()).map_err(|_| {
                NgcErrorInfo::new(
                    NgcErrorCode::InvalidArgument,
                    format!("invalid task_id `{}`", req.task_id),
                )
            })?;
            let task_engine = engine.task_engine().map_err(NgcErrorInfo::from)?;
            let perm = ctx_clone
                .peer
                .as_ref()
                .map_or("read", |p| derive_permission_from_scopes(&p.scopes));
            let caller = peer_caller_ctx(&ctx_clone, perm);
            let req_ctx = build_peer_request_context(&engine, &ctx_clone, &caller);

            let view = task_engine
                .gap_task(&req_ctx, task_id)
                .map_err(NgcErrorInfo::from)?
                .ok_or_else(|| {
                    NgcErrorInfo::new(
                        NgcErrorCode::NotFound,
                        format!("task `{}` not found", req.task_id),
                    )
                })?;
            Ok(task_view_to_proto(&view))
        })
    }

    fn cancel_task<'a>(
        &'a self,
        ctx: &'a InboundPeerContext,
        req: CancelTaskRequest,
    ) -> BoxFuture<'a, NgcResult<ProtoTaskStatus>> {
        let engine = Arc::clone(&self.engine);
        let ctx_clone = ctx.clone();

        Box::pin(async move {
            let task_id = TaskId::parse(req.task_id.trim()).map_err(|_| {
                NgcErrorInfo::new(
                    NgcErrorCode::InvalidArgument,
                    format!("invalid task_id `{}`", req.task_id),
                )
            })?;
            let task_engine = engine.task_engine().map_err(NgcErrorInfo::from)?;
            let perm = ctx_clone
                .peer
                .as_ref()
                .map_or("write", |p| derive_permission_from_scopes(&p.scopes));
            let caller = peer_caller_ctx(&ctx_clone, perm);
            let req_ctx = build_peer_request_context(&engine, &ctx_clone, &caller);
            let reason = (!req.reason.trim().is_empty()).then_some(req.reason.as_str());

            let view = scope_caller_ctx(caller, async move {
                task_engine.gap_cancel_task(&req_ctx, task_id, reason).await
            })
            .await
            .map_err(NgcErrorInfo::from)?;
            Ok(task_view_to_proto(&view))
        })
    }

    fn build_receipt(
        &self,
        ctx: &InboundPeerContext,
        operation: &str,
        result_hash: &str,
    ) -> Option<GapPeerReceipt> {
        let snap = pinned_snapshot(ctx, &self.engine);
        let peer_spec_hash = hex_encode(&snap.branch_set_hash);
        let peer_policy_version_hex = self.engine.policy().policy_version_hex().to_owned();
        let is_hex64 =
            |s: &str| s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        let peer_result_hash = if is_hex64(result_hash) {
            result_hash.to_owned()
        } else {
            hex_encode(&blake3_hash(
                format!("{}:{}:{}", ctx.request_id, operation, result_hash).as_bytes(),
            ))
        };
        let peer_audit_record_hash = hex_encode(&blake3_hash(
            format!(
                "{}:{}:{}:{}:{}",
                ctx.tenant_id,
                ctx.request_id,
                operation,
                peer_result_hash,
                self.clock.now_timestamp().unix_millis(),
            )
            .as_bytes(),
        ));
        let unsigned = json!({
            "peer_node_id": OMNI_NODE_ID,
            "peer_spec_hash": peer_spec_hash,
            "peer_policy_version_hex": peer_policy_version_hex,
            "peer_audit_record_hash": peer_audit_record_hash,
            "peer_result_hash": peer_result_hash,
        });
        let signature = self
            .engine
            .stores()
            .approval_signing_key
            .sign(unsigned.to_string().as_bytes())
            .ok()
            .map(|sig| base64_encode(&sig));
        Some(GapPeerReceipt {
            peer_node_id: OMNI_NODE_ID.to_owned(),
            peer_spec_hash,
            peer_policy_version_hex,
            peer_audit_record_hash,
            peer_result_hash,
            signature,
        })
    }
}

/// ServerCore type exposed over NGC-over-UDS (`~/.gap/run/omni-music.sock`, `FED-020`).
pub type OmniUdsPeerCore = gap_ngc_sdk::core::ServerCore<
    NgcPeerService<
        OmniPeerBackend,
        OmniUdsPeerIdentityVerifier,
        OmniPeerPolicyAuthorizer,
        OmniPeerReceiptHook,
    >,
>;

/// Resolves the canonical NGC-over-UDS socket path (`$HOME/.gap/run/omni-music.sock`, `FED-020`),
/// falling back to `temp_dir/omni-music-ngc.sock` if `HOME` contains whitespace or exceeds
/// safe Unix `sun_path` length bounds.
#[must_use]
pub fn resolve_ngc_peer_uds_socket_path(
    home_dir: Option<&std::path::Path>,
) -> std::path::PathBuf {
    if let Some(home) = home_dir {
        let candidate = home.join(".gap").join("run").join("omni-music.sock");
        let cand_str = candidate.to_string_lossy();
        if !cand_str.chars().any(char::is_whitespace) && cand_str.len() <= 96 {
            return candidate;
        }
    }
    std::env::temp_dir().join("omni-music-ngc.sock")
}

/// Builds a kernel-authenticated NGC-over-UDS [`ServerCore`] reusing [`OmniPeerBackend`],
/// [`OmniPeerPolicyAuthorizer`] (stamped with [`TransportOrigin::LocalUnixSocket`]), and
/// [`OmniPeerReceiptHook`] so external GAP Supergraphs can mount Omni Music purely over
/// `[branches.peer] transport = "unix"` without touching HTTP `:37711`.
#[must_use]
pub fn build_uds_peer_server_core(
    engine: Arc<OmniGapEngine>,
    handles: Arc<OmniRuntimeHandles>,
    clock: Arc<dyn Clock>,
    uds_enabled: Arc<AtomicBool>,
    peer_token_hash: Arc<RwLock<Option<String>>>,
    owner_uid: u32,
) -> Arc<OmniUdsPeerCore> {
    let peer_cfg = NgcPeerConfig {
        inbound_enabled: true,
        node_id: OMNI_NODE_ID.to_owned(),
        max_hops: OMNI_MAX_HOPS,
        require_client_cert: false,
        allow_insecure_no_auth: false,
        subgraph_query_enabled: true,
        ..NgcPeerConfig::default()
    };
    let verifier = Arc::new(OmniUdsPeerIdentityVerifier::new(
        Arc::clone(&uds_enabled),
        peer_token_hash,
    ));
    let authorizer = Arc::new(OmniPeerPolicyAuthorizer::new_with_origin(
        uds_enabled,
        Arc::clone(&engine),
        TransportOrigin::LocalUnixSocket,
        Some(owner_uid),
    ));
    let backend = Arc::new(OmniPeerBackend::new(
        Arc::clone(&engine),
        handles,
        Arc::clone(&clock),
    ));
    let receipt_hook = Arc::new(OmniPeerReceiptHook::new(engine, Arc::clone(&clock)));
    let service =
        NgcPeerService::with_components(peer_cfg, backend, verifier, authorizer, receipt_hook);
    service.into_server_core(SdkServerConfig::default().with_clock(clock))
}

/// Fail-closed inbound HTTP (`/gap/ngc/v1/*`) + gRPC (`/gap.ngc.v1.Connector/*`) federation gateway.
#[derive(Clone)]
pub struct OmniPeerGateway {
    engine: Arc<OmniGapEngine>,
    inbound_enabled: Arc<AtomicBool>,
    peer_token_hash: Arc<RwLock<Option<String>>>,
    http_router: Router,
    grpc_router: Router,
}

impl fmt::Debug for OmniPeerGateway {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OmniPeerGateway")
            .field("inbound_enabled", &self.is_inbound_enabled())
            .finish_non_exhaustive()
    }
}

impl OmniPeerGateway {
    /// Constructs a fail-closed federation gateway (`inbound_enabled = false` by default) and
    /// subscribes to `handles` federation toggle/token hooks.
    #[must_use]
    pub fn new(
        engine: Arc<OmniGapEngine>,
        handles: Arc<OmniRuntimeHandles>,
        clock: Arc<dyn Clock>,
        inbound_enabled: bool,
        peer_token: Option<&str>,
    ) -> Self {
        let inbound_flag = Arc::new(AtomicBool::new(inbound_enabled));
        let token_hash_lock = Arc::new(RwLock::new(None));

        let peer_cfg = NgcPeerConfig {
            inbound_enabled: true,
            node_id: OMNI_NODE_ID.to_owned(),
            max_hops: OMNI_MAX_HOPS,
            require_client_cert: false,
            allow_insecure_no_auth: false,
            subgraph_query_enabled: true,
            ..NgcPeerConfig::default()
        };

        let verifier = Arc::new(OmniPeerIdentityVerifier::new(
            Arc::clone(&inbound_flag),
            Arc::clone(&token_hash_lock),
        ));
        let authorizer = Arc::new(OmniPeerPolicyAuthorizer::new(
            Arc::clone(&inbound_flag),
            Arc::clone(&engine),
        ));
        let backend = Arc::new(OmniPeerBackend::new(
            Arc::clone(&engine),
            Arc::clone(&handles),
            Arc::clone(&clock),
        ));
        let receipt_hook = Arc::new(OmniPeerReceiptHook::new(
            Arc::clone(&engine),
            Arc::clone(&clock),
        ));

        let service =
            NgcPeerService::with_components(peer_cfg, backend, verifier, authorizer, receipt_hook);
        let core = service.into_server_core(SdkServerConfig::default().with_clock(clock));
        let http_router = NgcPeerService::http_router(Arc::clone(&core));
        let grpc_svc = NgcPeerService::grpc_service(core).into_server();
        let grpc_router = Router::new().route_service("/gap.ngc.v1.Connector/{*rpc}", grpc_svc);

        let gateway = Self {
            engine: Arc::clone(&engine),
            inbound_enabled: Arc::clone(&inbound_flag),
            peer_token_hash: Arc::clone(&token_hash_lock),
            http_router,
            grpc_router,
        };
        gateway.set_peer_token(peer_token);

        let toggle_flag = Arc::clone(&inbound_flag);
        handles.set_federation_toggle_hook(Arc::new(move |enabled| {
            toggle_flag.store(enabled, Ordering::Release);
        }));

        let tok_lock = Arc::clone(&token_hash_lock);
        let engine_for_tok = Arc::clone(&engine);
        handles.set_federation_token_hook(Arc::new(move |tok_opt: Option<&str>| {
            let next_hash = tok_opt.map(str::trim).filter(|s| !s.is_empty()).map(|raw| {
                engine_for_tok.register_secret(raw);
                hex_encode(&blake3_hash(raw.as_bytes()))
            });
            if let Ok(mut guard) = tok_lock.write() {
                *guard = next_hash;
            }
        }));

        gateway
    }

    /// Returns the HTTP `/gap/ngc/v1/*` `axum::Router` for direct mounting or testing.
    pub fn http_router(&self) -> Router {
        self.http_router.clone()
    }

    /// Returns the gRPC `/gap.ngc.v1.Connector/*` `axum::Router` for direct mounting or testing.
    pub fn grpc_router(&self) -> Router {
        self.grpc_router.clone()
    }

    /// Enables or disables inbound peer RPCs atomically.
    pub fn set_inbound_enabled(&self, enabled: bool) {
        self.inbound_enabled.store(enabled, Ordering::Release);
    }

    /// Returns `true` iff inbound federation peer RPCs are currently enabled.
    #[must_use]
    pub fn is_inbound_enabled(&self) -> bool {
        self.inbound_enabled.load(Ordering::Acquire)
    }

    /// Rotates or clears the dedicated BLAKE3 peer bearer token hash (`FED-008`, `SEC-041`).
    pub fn set_peer_token(&self, token: Option<&str>) {
        let next_hash = token.map(str::trim).filter(|s| !s.is_empty()).map(|raw| {
            self.engine.register_secret(raw);
            hex_encode(&blake3_hash(raw.as_bytes()))
        });
        if let Ok(mut guard) = self.peer_token_hash.write() {
            *guard = next_hash;
        }
    }

    /// Dispatches an inbound `/gap/ngc/v1/*` HTTP or `/gap.ngc.v1.Connector/*` gRPC peer request,
    /// failing closed with a `403 GAP_FORBIDDEN` JSON envelope when disabled (`FED-002`).
    pub async fn handle_http_or_grpc(&self, req: Request<Body>) -> Response<Body> {
        let request_id = req
            .headers()
            .get("x-request-id")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("peer-inbound")
            .to_owned();

        if !self.is_inbound_enabled() {
            let redactor = self.engine.redactor();
            let err = GapError::new(
                ErrorCode::Forbidden,
                "federation inbound peer RPCs are disabled (`federation_inbound_enabled = false`)",
            );
            let body = serialize_errors_envelope_with_redactor(
                vec![err],
                &request_id,
                Some(redactor.as_ref()),
            );
            let mut resp = Response::new(Body::from(body));
            *resp.status_mut() = StatusCode::FORBIDDEN;
            resp.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static(CONTENT_TYPE_APPLICATION_JSON),
            );
            if let Ok(v) = HeaderValue::from_str(&request_id) {
                resp.headers_mut().insert("x-request-id", v);
            }
            return resp;
        }

        let is_grpc = req.uri().path().starts_with("/gap.ngc.v1.Connector/");
        let router = if is_grpc {
            self.grpc_router.clone()
        } else {
            self.http_router.clone()
        };
        let receipt_requested = req
            .headers()
            .get(HDR_REQUEST_PEER_RECEIPT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| {
                let t = v.trim();
                t.eq_ignore_ascii_case("true") || t == "1"
            });

        let slot = Arc::new(Mutex::new(None));
        let slot_inner = Arc::clone(&slot);
        let deny_slot = Arc::new(Mutex::new(None));
        let deny_slot_inner = Arc::clone(&deny_slot);
        let mut resp = PEER_RECEIPT_SLOT
            .scope(slot_inner, async move {
                PEER_DENY_REASON_SLOT
                    .scope(deny_slot_inner, async move {
                        match router.oneshot(req).await {
                            Ok(r) => r,
                            Err(never) => match never {},
                        }
                    })
                    .await
            })
            .await;

        if !is_grpc && resp.status() == StatusCode::FORBIDDEN {
            let deny_opt = deny_slot.lock().ok().and_then(|g| g.clone());
            if let Some(detail) = deny_opt {
                let mut details = JsonMap::new();
                details.insert(
                    "gap_code".to_owned(),
                    JsonValue::String("GAP_FORBIDDEN".to_owned()),
                );
                details.insert(
                    "reason".to_owned(),
                    JsonValue::String(detail.reason.to_owned()),
                );
                if let Some(pid) = detail.policy_id {
                    details.insert("policy_id".to_owned(), JsonValue::String(pid));
                }
                if let Some(op) = detail.operation {
                    details.insert("operation".to_owned(), JsonValue::String(op));
                }
                let info = NgcErrorInfo::new(NgcErrorCode::PermissionDenied, detail.message)
                    .with_details(details);
                let proto = gap_ngc_sdk::error::ngc_error_to_proto(&info);
                if let Ok(bytes) = gap_ngc_sdk::json::to_json_vec(&proto) {
                    let new_len = bytes.len();
                    *resp.body_mut() = Body::from(bytes);
                    resp.headers_mut().insert(
                        header::CONTENT_TYPE,
                        HeaderValue::from_static(CONTENT_TYPE_APPLICATION_JSON),
                    );
                    if let Ok(len_val) = HeaderValue::from_str(&new_len.to_string()) {
                        resp.headers_mut().insert(header::CONTENT_LENGTH, len_val);
                    } else {
                        resp.headers_mut().remove(header::CONTENT_LENGTH);
                    }
                }
            }
        }

        if receipt_requested
            && resp.status().is_success()
            && !resp.headers().contains_key(HDR_PEER_RECEIPT)
        {
            if let Ok(guard) = slot.lock() {
                if let Some(ref receipt) = *guard {
                    if let Ok(json_str) = serde_json::to_string(receipt) {
                        if let (Ok(hdr_name), Ok(hdr_val)) = (
                            HeaderName::from_bytes(HDR_PEER_RECEIPT.as_bytes()),
                            HeaderValue::from_str(&json_str),
                        ) {
                            resp.headers_mut().insert(hdr_name, hdr_val);
                        }
                    }
                }
            }
        }

        resp
    }
}

fn pinned_snapshot(ctx: &InboundPeerContext, engine: &OmniGapEngine) -> Arc<Snapshot> {
    ctx.pinned_snapshot
        .as_ref()
        .and_then(|any| any.downcast_ref::<Arc<Snapshot>>().cloned())
        .unwrap_or_else(|| engine.pin_snapshot())
}

fn call_scope_from_peer_ctx(ctx: &InboundPeerContext) -> CallScope {
    CallScope {
        cancel: CancellationToken::new(),
        deadline: tokio::time::Instant::from_std(deadline_from_forwarded_ctx(
            ctx.forwarded_ctx.deadline_unix_ms,
        )),
        request_id: ctx.request_id.clone(),
        tenant_id: ctx.tenant_id.clone(),
        traceparent: ctx.traceparent.clone(),
        metadata: BTreeMap::new(),
    }
}

fn remaining_deadline_ms(deadline_unix_ms: i64) -> u64 {
    if deadline_unix_ms <= 0 {
        return 15_000;
    }
    let now_ms = SystemClock.now_timestamp().unix_millis();
    let rem = deadline_unix_ms.saturating_sub(now_ms);
    if rem <= 0 {
        100
    } else {
        u64::try_from(rem).unwrap_or(15_000).clamp(100, 60_000)
    }
}

fn deadline_from_forwarded_ctx(deadline_unix_ms: i64) -> Instant {
    if deadline_unix_ms <= 0 {
        return Instant::now() + Duration::from_secs(30);
    }
    let now_ms = SystemClock.now_timestamp().unix_millis();
    let rem_ms = deadline_unix_ms.saturating_sub(now_ms);
    if rem_ms <= 0 {
        Instant::now()
    } else {
        Instant::now() + Duration::from_millis(u64::try_from(rem_ms).unwrap_or(30_000))
    }
}

fn branch_query_err_to_ngc(err: gap_exec::connector_layer::BranchQueryError) -> NgcErrorInfo {
    match err {
        gap_exec::connector_layer::BranchQueryError::Connector(info) => info,
        gap_exec::connector_layer::BranchQueryError::Registry(ge) => NgcErrorInfo::from(ge),
    }
}

fn check_peer_branch_usable(snap: &Snapshot, uid: BranchUid) -> NgcResult<()> {
    let Some(bd) = snap.branches.get(&uid) else {
        return Ok(());
    };
    match bd.status {
        BranchStatus::Quarantined => Err(NgcErrorInfo::new(
            NgcErrorCode::FailedPrecondition,
            format!("branch `{}` is quarantined", bd.id),
        )),
        BranchStatus::Disabled => Err(NgcErrorInfo::new(
            NgcErrorCode::Unavailable,
            format!("branch `{}` is disabled", bd.id),
        )),
        BranchStatus::Active | BranchStatus::Drift => Ok(()),
    }
}

fn resolve_peer_operation<'a>(
    snap: &'a Snapshot,
    op: &str,
) -> Option<(BranchUid, &'a BranchDescriptor, &'a OperationDescriptor)> {
    let mut exact_qualified: Option<(BranchUid, &'a BranchDescriptor, &'a OperationDescriptor)> =
        None;
    let mut exact_name_matches: Vec<(BranchUid, &'a BranchDescriptor, &'a OperationDescriptor)> =
        Vec::new();
    for (&uid, bd) in &snap.branches {
        for od in &bd.operations {
            if od.id.as_str() == op {
                if exact_qualified.is_some() {
                    return None;
                }
                exact_qualified = Some((uid, bd, od));
            } else if od.id.name() == op {
                exact_name_matches.push((uid, bd, od));
            }
        }
    }
    if let Some(hit) = exact_qualified {
        return Some(hit);
    }
    if exact_name_matches.len() == 1 {
        return Some(exact_name_matches[0]);
    }
    if exact_name_matches.len() > 1 {
        return None;
    }

    let mut sanitized_matches: Vec<(BranchUid, &'a BranchDescriptor, &'a OperationDescriptor)> =
        Vec::new();
    for (&uid, bd) in &snap.branches {
        for od in &bd.operations {
            if od.id.as_str().replace('.', "_") == op {
                sanitized_matches.push((uid, bd, od));
            }
        }
    }
    if sanitized_matches.len() == 1 {
        return Some(sanitized_matches[0]);
    }
    None
}

fn resolve_peer_schema_field<'a>(
    snap: &'a Snapshot,
    op_str: &str,
    matched_branch: Option<&BranchDescriptor>,
    matched_op: Option<&OperationDescriptor>,
) -> Option<(&'a str, String, &'a apollo_compiler::ast::FieldDefinition)> {
    let query_ty = snap
        .schema
        .schema_definition
        .query
        .as_ref()
        .map_or("Query", |n| n.as_str());
    let mutation_ty = snap
        .schema
        .schema_definition
        .mutation
        .as_ref()
        .map_or("Mutation", |n| n.as_str());
    let subscription_ty = snap
        .schema
        .schema_definition
        .subscription
        .as_ref()
        .map_or("Subscription", |n| n.as_str());

    if let (Some(bd), Some(od)) = (matched_branch, matched_op) {
        let root_ty = match od.kind {
            OpKind::Query => query_ty,
            OpKind::Mutation => mutation_ty,
            OpKind::Subscription => subscription_ty,
            OpKind::Task => return None,
        };
        if let Some(obj) = snap.schema.get_object(root_ty) {
            let underscored = format!("{}_{}", bd.id.as_str(), od.id.name());
            if let Some(fd) = obj.fields.get(underscored.as_str()) {
                if snap
                    .ownership
                    .owner(&FieldCoordinate::new(root_ty, underscored.as_str()))
                    .is_none_or(|uid| uid == bd.uid)
                {
                    return Some((root_ty, underscored, fd));
                }
            }
            if let Some(fd) = obj.fields.get(od.id.name()) {
                if snap
                    .ownership
                    .owner(&FieldCoordinate::new(root_ty, od.id.name()))
                    .is_none_or(|uid| uid == bd.uid)
                {
                    return Some((root_ty, od.id.name().to_owned(), fd));
                }
            }
        }
    }

    let trimmed = op_str.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some((ty_part, field_part)) = trimmed.split_once('.') {
        for root_ty in [query_ty, mutation_ty, subscription_ty] {
            if ty_part == root_ty {
                if let Some(obj) = snap.schema.get_object(root_ty) {
                    if let Some(fd) = obj.fields.get(field_part) {
                        return Some((root_ty, field_part.to_owned(), fd));
                    }
                }
            }
        }
    }
    for root_ty in [query_ty, mutation_ty, subscription_ty] {
        if let Some(obj) = snap.schema.get_object(root_ty) {
            if let Some(fd) = obj.fields.get(trimmed) {
                return Some((root_ty, trimmed.to_owned(), fd));
            }
        }
    }
    None
}

fn derive_operation_classification(
    canonical_op_id: &str,
    field_name: &str,
    schema_field: Option<&(&str, String, &apollo_compiler::ast::FieldDefinition)>,
) -> String {
    let omni_cls = classification_for_operation(canonical_op_id, field_name);
    if omni_cls != "normal" {
        return omni_cls.to_owned();
    }
    if let Some((_, _, fd)) = schema_field {
        if let Some(dir) = fd.directives.get("classify") {
            for arg in &dir.arguments {
                if arg.name.as_str() == "label" {
                    if let AstValue::String(s) = &*arg.value {
                        return s.to_string();
                    }
                }
            }
        }
    }
    "normal".to_owned()
}

fn resolve_peer_placeholders_with_vars(
    val: &JsonValue,
    vars: &JsonMap<String, JsonValue>,
) -> JsonValue {
    match val {
        JsonValue::String(s) if s.starts_with('$') => {
            let var_name = &s[1..];
            vars.get(var_name).cloned().unwrap_or_else(|| val.clone())
        }
        JsonValue::Array(items) => JsonValue::Array(
            items
                .iter()
                .map(|i| resolve_peer_placeholders_with_vars(i, vars))
                .collect(),
        ),
        JsonValue::Object(map) => {
            let mut out = JsonMap::with_capacity(map.len());
            for (k, v) in map {
                out.insert(k.clone(), resolve_peer_placeholders_with_vars(v, vars));
            }
            JsonValue::Object(out)
        }
        other => other.clone(),
    }
}

fn check_embedding_space_field(
    val: &JsonValue,
    label: &str,
    expected: Option<&str>,
) -> NgcResult<()> {
    match val {
        JsonValue::Null => Ok(()),
        JsonValue::String(s) => {
            let actual = s.trim();
            if actual.starts_with('$') {
                return Err(NgcErrorInfo::new(
                    if expected.is_some() {
                        NgcErrorCode::PermissionDenied
                    } else {
                        NgcErrorCode::InvalidArgument
                    },
                    format!("unresolved placeholder in {label}"),
                ));
            }
            if actual.is_empty() {
                return Err(NgcErrorInfo::new(
                    NgcErrorCode::InvalidArgument,
                    format!("{label} must be a non-empty string"),
                ));
            }
            if let Some(exp) = expected {
                if actual != exp {
                    return Err(forbidden_error());
                }
            }
            Ok(())
        }
        _ => Err(NgcErrorInfo::new(
            NgcErrorCode::InvalidArgument,
            format!("{label} must be a string"),
        )),
    }
}

fn validate_embedding_space_args_map(
    ctx_space: Option<&str>,
    args: &JsonMap<String, JsonValue>,
) -> NgcResult<()> {
    let expected = ctx_space.map(str::trim).filter(|s| !s.is_empty());
    if let Some(space_val) = args.get("space") {
        check_embedding_space_field(space_val, "arguments.space", expected)?;
    }
    if let Some(JsonValue::Object(input_obj)) = args.get("input") {
        if let Some(space_val) = input_obj.get("space") {
            check_embedding_space_field(space_val, "arguments.input.space", expected)?;
        }
    }
    Ok(())
}

fn validate_embedding_space_struct(
    ctx_space: Option<&str>,
    raw: Option<&prost_types::Struct>,
) -> NgcResult<()> {
    let Some(st) = raw else {
        return Ok(());
    };
    let map = prost_struct_to_json_map_strict(st)?;
    validate_embedding_space_args_map(ctx_space, &map)
}

fn task_view_to_proto(view: &TaskView) -> ProtoTaskStatus {
    let state = match view.state {
        StoreTaskStatus::Submitted => TaskState::Submitted as i32,
        StoreTaskStatus::Working => TaskState::Working as i32,
        StoreTaskStatus::InputRequired => TaskState::InputRequired as i32,
        StoreTaskStatus::AuthRequired => TaskState::AuthRequired as i32,
        StoreTaskStatus::Completed => TaskState::Completed as i32,
        StoreTaskStatus::Failed => TaskState::Failed as i32,
        StoreTaskStatus::Canceled => TaskState::Canceled as i32,
        StoreTaskStatus::Rejected => TaskState::Rejected as i32,
    };
    let first_err = view.steps.iter().find_map(|s| s.error.as_ref());
    let message = if let Some(ref pa) = view.pending_approval {
        pa.summary.clone()
    } else if let Some(err) = first_err {
        err.message.clone()
    } else {
        String::new()
    };
    let input_request = view
        .pending_approval
        .as_ref()
        .map(|p| p.summary.clone())
        .unwrap_or_default();
    let error = first_err.map(|e| NgcError {
        code: NgcErrorCode::Internal as i32,
        message: e.message.clone(),
        retryable: false,
        retry_after_ms: 0,
        details: None,
    });
    let artifacts = view
        .artifacts
        .iter()
        .map(|art| Artifact {
            id: art.id.clone(),
            name: art.name.clone().unwrap_or_default(),
            media_type: art.media_type.clone(),
            data: art.data.as_ref().map(json_value_to_prost_struct),
            uri: art.uri.clone().unwrap_or_default(),
            sha256: art.sha256.clone().unwrap_or_default(),
        })
        .collect();

    let ms = view.updated_at.unix_millis();
    let updated_at = Some(prost_types::Timestamp {
        seconds: ms.div_euclid(1_000),
        nanos: i32::try_from(ms.rem_euclid(1_000) * 1_000_000).unwrap_or(0),
    });

    ProtoTaskStatus {
        task_id: view.id.to_string(),
        state,
        message,
        artifacts,
        input_request,
        updated_at,
        seq: view.last_seq,
        error,
    }
}

fn build_peer_task_step(
    snap: &Snapshot,
    bd: &BranchDescriptor,
    od: &OperationDescriptor,
    args_map: &JsonMap<String, JsonValue>,
) -> TaskStepKind {
    if let Some((root_ty, field_name, fd)) =
        resolve_peer_schema_field(snap, od.id.as_str(), Some(bd), Some(od))
    {
        if matches!(root_ty, "Query" | "Mutation") {
            let op_kw = if root_ty == "Mutation" {
                "mutation"
            } else {
                "query"
            };
            let mut var_decls = Vec::new();
            let mut arg_uses = Vec::new();
            for arg in &fd.arguments {
                let name = arg.name.as_str();
                if args_map.contains_key(name) {
                    var_decls.push(format!("${name}: {}", arg.ty));
                    arg_uses.push(format!("{name}: ${name}"));
                }
            }
            let sel = build_selection_for_type(snap, fd.ty.inner_named_type().as_str(), 0);
            let call = if arg_uses.is_empty() {
                format!("{field_name}{sel}")
            } else {
                format!("{field_name}({}){sel}", arg_uses.join(", "))
            };
            let document = if var_decls.is_empty() {
                format!("{op_kw} {{ {call} }}")
            } else {
                format!("{op_kw} ({}) {{ {call} }}", var_decls.join(", "))
            };
            return TaskStepKind::Gapql {
                document,
                variables: JsonValue::Object(args_map.clone()),
            };
        }
    }

    TaskStepKind::Operation {
        operation: od.id.as_str().to_owned(),
        variables: JsonValue::Object(args_map.clone()),
    }
}

fn build_selection_for_type(snap: &Snapshot, ty_name: &str, depth: usize) -> String {
    match snap.schema.types.get(ty_name) {
        Some(ExtendedType::Object(obj)) => {
            if depth >= 2 {
                return " { __typename }".to_owned();
            }
            let mut fields = Vec::new();
            for (fname, fdef) in &obj.fields {
                let sname = fname.as_str();
                if sname.starts_with("__") {
                    continue;
                }
                if fdef
                    .arguments
                    .iter()
                    .any(|a| a.ty.is_non_null() && a.default_value.is_none())
                {
                    continue;
                }
                let inner = fdef.ty.inner_named_type().as_str();
                match snap.schema.types.get(inner) {
                    Some(ExtendedType::Scalar(_) | ExtendedType::Enum(_)) | None => {
                        fields.push(sname.to_owned());
                    }
                    Some(ExtendedType::Object(_)) if depth + 1 < 2 => {
                        let sub = build_selection_for_type(snap, inner, depth + 1);
                        fields.push(format!("{sname}{sub}"));
                    }
                    _ => {}
                }
            }
            if fields.is_empty() {
                " { __typename }".to_owned()
            } else {
                format!(" {{ {} }}", fields.join(" "))
            }
        }
        Some(ExtendedType::Interface(_) | ExtendedType::Union(_)) => " { __typename }".to_owned(),
        _ => String::new(),
    }
}

struct PeerJoinSpec {
    lhs_path: Vec<String>,
    field_name: String,
    edge: JoinEdge,
    rhs_selection: Option<ProtoSelection>,
}

fn query_op_return_type<'a>(snap: &'a Snapshot, op_name: &str) -> Option<&'a str> {
    let query_root_name = snap.schema.root_operation(OperationType::Query)?;
    let ExtendedType::Object(root_obj) = snap.schema.types.get(query_root_name.as_str())? else {
        return None;
    };
    let fdef = root_obj.fields.get(op_name)?;
    Some(fdef.ty.inner_named_type().as_str())
}

fn type_has_field(snap: &Snapshot, ty_name: &str, field_name: &str) -> bool {
    matches!(
        snap.schema.types.get(ty_name),
        Some(ExtendedType::Object(obj)) if obj.fields.contains_key(field_name)
    )
}

fn collect_requested_peer_joins(
    snap: &Snapshot,
    lhs_type_name: &str,
    selection: &ProtoSelection,
    prefix_path: &[String],
    out: &mut Vec<PeerJoinSpec>,
) {
    let lhs_obj = match snap.schema.types.get(lhs_type_name) {
        Some(ExtendedType::Object(obj)) => Some(obj),
        _ => None,
    };
    for field in &selection.fields {
        if let Some(edge) = snap.joins.lookup(lhs_type_name, &field.name) {
            out.push(PeerJoinSpec {
                lhs_path: prefix_path.to_vec(),
                field_name: field.name.clone(),
                edge: edge.clone(),
                rhs_selection: field.children.clone(),
            });
            continue;
        }
        if let Some(ref child_sel) = field.children {
            if !child_sel.fields.is_empty() {
                if let Some(obj) = lhs_obj {
                    if let Some(fdef) = obj.fields.get(field.name.as_str()) {
                        let child_ty = fdef.ty.inner_named_type().as_str();
                        let mut next_prefix = prefix_path.to_vec();
                        next_prefix.push(field.name.clone());
                        collect_requested_peer_joins(snap, child_ty, child_sel, &next_prefix, out);
                    }
                }
            }
        }
    }
}

fn collect_lhs_maps<'a>(
    val: &'a JsonValue,
    path: &[String],
    out: &mut Vec<&'a JsonMap<String, JsonValue>>,
) {
    match val {
        JsonValue::Array(items) => {
            for item in items {
                collect_lhs_maps(item, path, out);
            }
        }
        JsonValue::Object(map) => {
            if let Some((head, tail)) = path.split_first() {
                if let Some(child) = map.get(head) {
                    collect_lhs_maps(child, tail, out);
                }
            } else {
                out.push(map);
            }
        }
        _ => {}
    }
}

fn collect_lhs_maps_mut<'a>(
    val: &'a mut JsonValue,
    path: &[String],
    out: &mut Vec<&'a mut JsonMap<String, JsonValue>>,
) {
    match val {
        JsonValue::Array(items) => {
            for item in items {
                collect_lhs_maps_mut(item, path, out);
            }
        }
        JsonValue::Object(map) => {
            if let Some((head, tail)) = path.split_first() {
                if let Some(child) = map.get_mut(head) {
                    collect_lhs_maps_mut(child, tail, out);
                }
            } else {
                out.push(map);
            }
        }
        _ => {}
    }
}

fn extract_join_key_tuple(
    map: &JsonMap<String, JsonValue>,
    edge: &JoinEdge,
) -> Option<(String, Vec<JsonValue>)> {
    let mut vals = Vec::with_capacity(edge.keys.len());
    for kp in &edge.keys {
        let val = map.get(&kp.source_field)?;
        if val.is_null() {
            return None;
        }
        vals.push(val.clone());
    }
    let canon = serde_json::to_string(&vals).ok()?;
    Some((canon, vals))
}

fn hydrate_peer_joins_on_values<'a>(
    snap: Arc<Snapshot>,
    engine: Arc<OmniGapEngine>,
    peer_ctx: InboundPeerContext,
    lhs_root_type: String,
    specs: Vec<PeerJoinSpec>,
    roots: &'a mut [JsonValue],
) -> BoxFuture<'a, NgcResult<()>> {
    Box::pin(async move {
        let perm = peer_ctx
            .peer
            .as_ref()
            .map_or("read", |p| derive_permission_from_scopes(&p.scopes));
        let registry = engine.registry();

        for spec in specs {
            let wrap_value_key = !type_has_field(&snap, &lhs_root_type, "value");
            let mut key_to_idx: BTreeMap<String, usize> = BTreeMap::new();
            let mut unique_keys: Vec<Vec<JsonValue>> = Vec::new();
            for root in roots.iter() {
                let target_root = if wrap_value_key {
                    root.as_object()
                        .filter(|m| m.len() == 1)
                        .and_then(|m| m.get("value"))
                        .unwrap_or(root)
                } else {
                    root
                };
                let mut lhs_maps = Vec::new();
                collect_lhs_maps(target_root, &spec.lhs_path, &mut lhs_maps);
                for map in lhs_maps {
                    if let Some((canon, vals)) = extract_join_key_tuple(map, &spec.edge) {
                        if let std::collections::btree_map::Entry::Vacant(e) =
                            key_to_idx.entry(canon)
                        {
                            let idx = unique_keys.len();
                            e.insert(idx);
                            unique_keys.push(vals);
                        }
                    }
                }
            }

            let mut resolved_by_idx: Vec<Vec<JsonValue>> = vec![Vec::new(); unique_keys.len()];
            if !unique_keys.is_empty() {
                let target_branch_id = spec.edge.target_operation.branch().clone();
                let target_op_name = spec.edge.target_operation.name().to_owned();
                if let Some((target_uid, _)) = snap
                    .branches
                    .iter()
                    .find(|(_, bd)| bd.id == target_branch_id)
                {
                    if check_peer_branch_usable(&snap, *target_uid).is_ok() {
                        let foreach: Vec<gap_proto::ngc::v1::VariableSet> = unique_keys
                            .iter()
                            .enumerate()
                            .map(|(i, tuple)| {
                                let mut m = JsonMap::new();
                                for (kp, kval) in spec.edge.keys.iter().zip(tuple.iter()) {
                                    m.insert(kp.target_argument.clone(), kval.clone());
                                }
                                gap_proto::ngc::v1::VariableSet {
                                    index: u32::try_from(i).unwrap_or(u32::MAX),
                                    values: Some(json_map_to_prost_struct(&m)),
                                }
                            })
                            .collect();
                        let join_req = QueryRequest {
                            ctx: Some(peer_ctx.forwarded_ctx.clone()),
                            operation: target_op_name.clone(),
                            foreach,
                            ..QueryRequest::default()
                        };
                        let caller = peer_caller_ctx(&peer_ctx, perm);
                        let scope = call_scope_from_peer_ctx(&peer_ctx);
                        let reg_c = Arc::clone(&registry);
                        let target_uid_val = *target_uid;
                        let open_res = scope_caller_ctx(caller, async move {
                            reg_c
                                .open_query(&target_uid_val, join_req, scope)
                                .await
                                .map_err(branch_query_err_to_ngc)
                        })
                        .await;
                        if let Ok(join_stream) = open_res {
                            if let Ok(collected) = ForeachCollector::new(unique_keys.len())
                                .collect_stream(join_stream)
                                .await
                            {
                                let rhs_ret_ty = query_op_return_type(&snap, &target_op_name);
                                let rhs_unwrap_value = rhs_ret_ty
                                    .is_some_and(|ty| !type_has_field(&snap, ty, "value"));
                                let mut flat_rhs_rows: Vec<JsonValue> = Vec::new();
                                let mut slot_ranges: Vec<(usize, usize)> =
                                    Vec::with_capacity(collected.slots.len());
                                for slot in collected.slots {
                                    let start = flat_rhs_rows.len();
                                    if let Ok(rows) = slot {
                                        for r in rows {
                                            let m = prost_struct_to_map(Some(&r));
                                            let val = if rhs_unwrap_value && m.len() == 1 {
                                                m.get("value")
                                                    .cloned()
                                                    .unwrap_or(JsonValue::Object(m))
                                            } else {
                                                JsonValue::Object(m)
                                            };
                                            flat_rhs_rows.push(val);
                                        }
                                    }
                                    slot_ranges.push((start, flat_rhs_rows.len()));
                                }

                                if let (Some(rhs_sel), Some(rhs_ty)) =
                                    (spec.rhs_selection.as_ref(), rhs_ret_ty)
                                {
                                    if !rhs_sel.fields.is_empty() && !flat_rhs_rows.is_empty() {
                                        let mut sub_specs = Vec::new();
                                        collect_requested_peer_joins(
                                            &snap,
                                            rhs_ty,
                                            rhs_sel,
                                            &[],
                                            &mut sub_specs,
                                        );
                                        if !sub_specs.is_empty() {
                                            hydrate_peer_joins_on_values(
                                                Arc::clone(&snap),
                                                Arc::clone(&engine),
                                                peer_ctx.clone(),
                                                rhs_ty.to_owned(),
                                                sub_specs,
                                                &mut flat_rhs_rows,
                                            )
                                            .await?;
                                        }
                                    }
                                }

                                for (slot_idx, (start, end)) in
                                    slot_ranges.into_iter().enumerate()
                                {
                                    if slot_idx < resolved_by_idx.len() {
                                        resolved_by_idx[slot_idx] =
                                            flat_rhs_rows[start..end].to_vec();
                                    }
                                }
                            }
                        }
                    }
                }
            }

            for root in roots.iter_mut() {
                let target_root = if wrap_value_key {
                    let is_wrapped = root
                        .as_object()
                        .is_some_and(|m| m.len() == 1 && m.contains_key("value"));
                    if is_wrapped {
                        root.as_object_mut()
                            .and_then(|m| m.get_mut("value"))
                            .unwrap()
                    } else {
                        root
                    }
                } else {
                    root
                };
                let mut lhs_maps = Vec::new();
                collect_lhs_maps_mut(target_root, &spec.lhs_path, &mut lhs_maps);
                for map in lhs_maps {
                    let matched = extract_join_key_tuple(map, &spec.edge)
                        .and_then(|(canon, _)| key_to_idx.get(&canon).copied())
                        .and_then(|idx| resolved_by_idx.get(idx))
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    let attached = match spec.edge.cardinality {
                        JoinCardinality::OneToOne | JoinCardinality::ManyToOne => {
                            matched.first().cloned().unwrap_or(JsonValue::Null)
                        }
                        JoinCardinality::OneToMany | JoinCardinality::ManyToMany => {
                            JsonValue::Array(matched.to_vec())
                        }
                    };
                    map.insert(spec.field_name.clone(), attached);
                }
            }
        }
        Ok(())
    })
}

async fn hydrate_peer_joins_on_stream(
    mut stream: BoxStream<QueryResponse>,
    snap: Arc<Snapshot>,
    engine: Arc<OmniGapEngine>,
    peer_ctx: InboundPeerContext,
    op_name: String,
    selection: Option<ProtoSelection>,
) -> NgcResult<BoxStream<QueryResponse>> {
    let Some(sel) = selection.as_ref().filter(|s| !s.fields.is_empty()) else {
        return Ok(stream);
    };
    let Some(root_ty) = query_op_return_type(&snap, &op_name).map(str::to_owned) else {
        return Ok(stream);
    };
    let mut specs = Vec::new();
    collect_requested_peer_joins(&snap, &root_ty, sel, &[], &mut specs);
    if specs.is_empty() {
        return Ok(stream);
    }

    let mut items: Vec<NgcResult<QueryResponse>> = Vec::new();
    let mut locations: Vec<(usize, usize)> = Vec::new();
    let mut roots: Vec<JsonValue> = Vec::new();
    while let Some(item) = stream.next().await {
        if let Ok(QueryResponse {
            chunk: Some(query_response::Chunk::Rows(ref chunk)),
        }) = item
        {
            let item_idx = items.len();
            for (row_idx, row) in chunk.rows.iter().enumerate() {
                locations.push((item_idx, row_idx));
                roots.push(JsonValue::Object(prost_struct_to_map(Some(row))));
            }
        }
        items.push(item);
    }

    if !roots.is_empty() {
        hydrate_peer_joins_on_values(snap, engine, peer_ctx, root_ty, specs, &mut roots).await?;
        for ((item_idx, row_idx), val) in locations.into_iter().zip(roots) {
            if let Some(Ok(QueryResponse {
                chunk: Some(query_response::Chunk::Rows(ref mut chunk)),
            })) = items.get_mut(item_idx)
            {
                if let JsonValue::Object(m) = val {
                    chunk.rows[row_idx] = json_map_to_prost_struct(&m);
                }
            }
        }
    }

    Ok(Box::pin(futures_util::stream::iter(items)) as BoxStream<QueryResponse>)
}

fn apply_selection_to_query_stream(
    stream: BoxStream<QueryResponse>,
    selection: Option<ProtoSelection>,
) -> BoxStream<QueryResponse> {
    let Some(sel) = selection else {
        return stream;
    };
    if sel.fields.is_empty() {
        return stream;
    }
    let projected = stream.map(move |item| match item {
        Ok(QueryResponse {
            chunk: Some(query_response::Chunk::Rows(mut chunk)),
        }) => {
            chunk.rows = chunk
                .rows
                .iter()
                .map(|row| project_prost_struct_with_selection(row, &sel))
                .collect();
            Ok(QueryResponse {
                chunk: Some(query_response::Chunk::Rows(chunk)),
            })
        }
        other => other,
    });
    Box::pin(projected)
}

fn project_prost_struct_with_selection(
    row: &prost_types::Struct,
    sel: &ProtoSelection,
) -> prost_types::Struct {
    if sel.fields.is_empty() {
        return row.clone();
    }
    let map = prost_struct_to_map(Some(row));
    let selects_value = sel.fields.iter().any(|f| f.name == "value");
    if map.len() == 1 && !selects_value {
        if let Some(inner) = map.get("value") {
            match inner {
                JsonValue::Object(inner_map) => {
                    let projected = project_json_map_with_fields(inner_map, &sel.fields);
                    return json_map_to_prost_struct(&projected);
                }
                JsonValue::Array(_) => {
                    let projected_inner = project_json_value_with_fields(inner, &sel.fields);
                    let mut wrapped = JsonMap::new();
                    wrapped.insert("value".to_owned(), projected_inner);
                    return json_map_to_prost_struct(&wrapped);
                }
                _ => {}
            }
        }
    }
    let projected = project_json_map_with_fields(&map, &sel.fields);
    json_map_to_prost_struct(&projected)
}

fn project_json_value_with_fields(val: &JsonValue, fields: &[ProtoSelectionField]) -> JsonValue {
    if fields.is_empty() {
        return val.clone();
    }
    match val {
        JsonValue::Object(map) => JsonValue::Object(project_json_map_with_fields(map, fields)),
        JsonValue::Array(items) => JsonValue::Array(
            items
                .iter()
                .map(|item| project_json_value_with_fields(item, fields))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn project_json_map_with_fields(
    map: &JsonMap<String, JsonValue>,
    fields: &[ProtoSelectionField],
) -> JsonMap<String, JsonValue> {
    let mut out = JsonMap::with_capacity(fields.len());
    for field in fields {
        let Some(val) = map.get(&field.name) else {
            continue;
        };
        let out_key = if field.alias.trim().is_empty() {
            field.name.clone()
        } else {
            field.alias.clone()
        };
        let projected_val = match field.children.as_ref() {
            Some(child_sel) if !child_sel.fields.is_empty() => {
                project_json_value_with_fields(val, &child_sel.fields)
            }
            _ => val.clone(),
        };
        out.insert(out_key, projected_val);
    }
    out
}

fn parse_json_selection(raw: Option<&JsonValue>) -> Option<ProtoSelection> {
    let obj = raw?.as_object()?;
    let raw_fields = obj.get("fields")?.as_array()?;
    let mut fields = Vec::with_capacity(raw_fields.len());
    for fval in raw_fields {
        let fobj = fval.as_object()?;
        let name = fobj.get("name")?.as_str()?.trim().to_owned();
        if name.is_empty() {
            continue;
        }
        let alias = fobj
            .get("alias")
            .and_then(JsonValue::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_owned();
        let children = parse_json_selection(fobj.get("children"));
        fields.push(ProtoSelectionField {
            name,
            alias,
            args: None,
            children,
        });
    }
    Some(ProtoSelection { fields })
}

#[cfg(test)]
mod peer_prefix_tests {
    use super::*;

    #[test]
    fn peer_subject_and_device_id_never_duplicate_prefix() {
        for (raw, expected_sanitized, expected_device) in [
            ("uds-peer", "peer:uds-peer", "peer:uds-peer"),
            (
                "supergraph-operator",
                "peer:supergraph-operator",
                "peer:supergraph-operator",
            ),
            (
                "peer:supergraph-operator",
                "peer:supergraph-operator",
                "peer:supergraph-operator",
            ),
            (
                "peer:peer:supergraph-operator",
                "peer:supergraph-operator",
                "peer:supergraph-operator",
            ),
            ("peer:", "peer:federated", "peer:anonymous"),
            ("", "peer:federated", "peer:anonymous"),
        ] {
            assert_eq!(
                sanitize_unverified_peer_subject(Some(raw.to_owned())),
                expected_sanitized,
                "sanitize_unverified_peer_subject({raw:?})"
            );
            assert_eq!(
                normalize_peer_device_id(raw),
                expected_device,
                "normalize_peer_device_id({raw:?})"
            );
        }
        assert_eq!(sanitize_unverified_peer_subject(None), "peer:federated");
    }
}
