//! GAP HTTP/SSE transport gateway for Omni Music (`GraphQL-over-HTTP`, `graphql-sse`,
//! `MCP`, `AG-UI`, `A2A`, `/healthz`, `/readyz`, `/metrics`).

use std::convert::Infallible;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Instant;

use axum::body::{Body, Bytes};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Request, Response, StatusCode, header};
use futures_util::StreamExt;
use gap_a2a::{
    A2A_PROTOCOL_VERSION, A2aFacade, A2aFacadeConfig, AgentCard, AgentInterface,
    AgentProtocolBinding, CostTier, ExecutionClass, FleetIntrospectionPolicy,
    GAP_RUNTIME_PROFILE_EXT_URI, GAP_TRACE_EXT_URI, LocalityClass, RuntimeCapabilities,
    RuntimeProfile, SCOPE_HOP_HEADER, SCOPE_TRACE_PATH_HEADER,
    build_agent_card_with_profile_and_redactor, sign_agent_card_mldsa65,
};
use gap_agui::{AgUiConfig, AgUiEvent, AgUiFacade, RunOutcome};
use gap_core::clock::{Clock, SystemClock};
use gap_core::config::{A2aRuntimeProfile, A2aSectionConfig};
use gap_core::context::{AttrValue, RequestContext};
use gap_core::error::{ErrorCode, GapError, GapResult};
use gap_core::ids::{IdempotencyKey, TaskId};
use gap_core::traits::{
    BoxFuture, GraphqlEngine, GraphqlRequest, GraphqlResponse, HttpExchangeRequest, HttpModule,
};
use gap_exec::mutate::PendingApproval;
use gap_mcp::inbound::{
    McpFacade, TaskBackend as McpTaskBackend, TaskDecision as McpTaskDecision,
};
use gap_sec::crypto::MlDsa65SigningKey;
use gap_sec::json::JsonValue as GapJsonValue;
use gap_sec::vault::Redactor;
use gap_store::TaskStore;
use gap_transport::gateway::{
    check_post_content_type, read_body_bounded, resolve_request_id, resolve_trace_context,
};
use gap_transport::metrics::{RouteLabel, TransportMetrics};
use gap_transport::modules::{path_matches_prefix, status_for_error};
use gap_transport::operation::{
    CONTENT_TYPE_APPLICATION_JSON, CONTENT_TYPE_EVENT_STREAM, NegotiatedMedia, negotiate_accept,
    parse_post_json_body, serialize_errors_envelope_with_redactor,
};
use gap_transport::sse::{SseStreamHandle, build_sse_response, format_sse_complete, format_sse_next};
use gap_transport::{AdmissionGuard, DEFAULT_MAX_JSON_DEPTH, PipelineError, ResponseCacheStatus};
use serde_json::{Map as JsonMap, Value as JsonValue, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::connectors::OmniRuntimeHandles;
use crate::gap_gateway::a2a_backend::OmniA2aTaskBackend;
use crate::gap_gateway::caller_ctx::{
    OmniCallerCtx, sanitize_graphql_inputs, sanitize_json_args_c1_c2, scope_caller_ctx,
};
use crate::gap_gateway::engine::{OMNI_MAX_HOPS, OMNI_NODE_ID, OmniGapEngine};
use crate::gap_gateway::peer_inbound::OmniPeerGateway;
use crate::gap_gateway::visibility::{OmniMcpVisibility, omni_mcp_facade_config};

/// Maximum incoming GAP HTTP request payload (`1 MiB` for `/graphql`).
pub const MAX_GRAPHQL_BODY_BYTES: u64 = 1024 * 1024;
/// Maximum incoming payload for mounted GAP protocol facades (`4 MiB`).
pub const MAX_MODULE_BODY_BYTES: u64 = 4 * 1024 * 1024;

const CONTENT_TYPE_PROMETHEUS: &str = "text/plain; version=0.0.4; charset=utf-8";

// ── McpFacade TaskBackend ────────────────────────────────────────────

#[derive(Debug)]
pub struct OmniMcpTaskBackend {
    engine: Arc<OmniGapEngine>,
}

impl OmniMcpTaskBackend {
    #[must_use]
    pub fn new(engine: Arc<OmniGapEngine>) -> Self {
        Self { engine }
    }

    async fn exec_doc(
        &self,
        ctx: &RequestContext,
        query: &str,
        vars: JsonMap<String, JsonValue>,
    ) -> GapResult<JsonValue> {
        let req = GraphqlRequest {
            query: Some(query.to_owned()),
            operation_name: None,
            variables: vars,
            extensions: JsonMap::new(),
        };
        let resp = self.engine.execute(ctx, req).await;
        if let Some(first_err) = resp.errors.into_iter().next() {
            return Err(first_err);
        }
        Ok(resp.data.unwrap_or(JsonValue::Null))
    }
}

impl McpTaskBackend for OmniMcpTaskBackend {
    fn get<'a>(&'a self, ctx: &'a RequestContext, id: &'a str) -> BoxFuture<'a, GapResult<JsonValue>> {
        Box::pin(async move {
            let mut vars = JsonMap::new();
            vars.insert("id".to_owned(), JsonValue::String(id.to_owned()));
            let q = r#"
                query($id: ID!) {
                    gap {
                        task(id: $id) {
                            id
                            contextId
                            state
                            strategy
                            steps {
                                id
                                state
                                result
                                error { code message retryable }
                            }
                            artifacts { id name mediaType data uri sha256 }
                            pendingApproval { id action summary sideEffect expiresAt }
                            createdAt
                            updatedAt
                            deadlineAt
                            lastSeq
                            error { code message retryable }
                        }
                    }
                }
            "#;
            let data = self.exec_doc(ctx, q, vars).await?;
            Ok(data
                .get("gap")
                .and_then(|g| g.get("task"))
                .cloned()
                .unwrap_or(JsonValue::Null))
        })
    }

    fn list<'a>(
        &'a self,
        ctx: &'a RequestContext,
        input: Option<&'a JsonMap<String, JsonValue>>,
    ) -> BoxFuture<'a, GapResult<JsonValue>> {
        Box::pin(async move {
            let mut vars = JsonMap::new();
            if let Some(map) = input {
                if let Some(v) = map.get("limit").or_else(|| map.get("first")) {
                    vars.insert("first".to_owned(), v.clone());
                }
                if let Some(v) = map.get("after") {
                    vars.insert("after".to_owned(), v.clone());
                }
                if let Some(v) = map.get("filter") {
                    vars.insert("filter".to_owned(), v.clone());
                }
            }
            let q = r#"
                query($filter: TaskFilter, $first: Int, $after: Cursor) {
                    gap {
                        tasks(filter: $filter, first: $first, after: $after) {
                            nodes {
                                id
                                contextId
                                state
                                strategy
                                pendingApproval { id action summary sideEffect expiresAt }
                                createdAt
                                updatedAt
                                lastSeq
                            }
                            pageInfo {
                                hasNextPage
                                endCursor
                            }
                        }
                    }
                }
            "#;
            let data = self.exec_doc(ctx, q, vars).await?;
            Ok(data
                .get("gap")
                .and_then(|g| g.get("tasks"))
                .and_then(|t| t.get("nodes"))
                .cloned()
                .unwrap_or_else(|| JsonValue::Array(Vec::new())))
        })
    }

    fn cancel<'a>(
        &'a self,
        ctx: &'a RequestContext,
        id: &'a str,
    ) -> BoxFuture<'a, GapResult<JsonValue>> {
        Box::pin(async move {
            let mut vars = JsonMap::new();
            vars.insert("id".to_owned(), JsonValue::String(id.to_owned()));
            let q = r#"
                mutation($id: ID!) {
                    gap {
                        cancelTask(id: $id) {
                            id
                            state
                            updatedAt
                            lastSeq
                        }
                    }
                }
            "#;
            let data = self.exec_doc(ctx, q, vars).await?;
            Ok(data
                .get("gap")
                .and_then(|g| g.get("cancelTask"))
                .cloned()
                .unwrap_or(JsonValue::Null))
        })
    }

    fn decide<'a>(
        &'a self,
        ctx: &'a RequestContext,
        id: &'a str,
        decision: McpTaskDecision,
        note: Option<&'a str>,
    ) -> BoxFuture<'a, GapResult<JsonValue>> {
        Box::pin(async move {
            let parsed_tid = id.parse::<TaskId>().map_err(|_| {
                GapError::new(ErrorCode::ValidationError, format!("invalid task id `{id}`"))
            })?;
            let tenant = ctx.tenant_scope();
            let rec = self
                .engine
                .stores()
                .tasks
                .get_task(&tenant, parsed_tid)
                .map_err(|e| e.into_gap_error("mcp-decide-lookup"))?
                .ok_or_else(|| GapError::new(ErrorCode::TaskNotFound, format!("task `{id}` not found")))?;
            let pending = serde_json::from_str::<PendingApproval>(&rec.payload_json).map_err(|_| {
                GapError::new(
                    ErrorCode::TaskInvalidState,
                    format!("task `{id}` has no pending approval payload"),
                )
            })?;

            let dec_enum = match decision {
                McpTaskDecision::Approve => "APPROVE",
                McpTaskDecision::Deny => "DENY",
            };
            let mut vars = JsonMap::new();
            vars.insert("taskId".to_owned(), JsonValue::String(id.to_owned()));
            vars.insert(
                "approvalId".to_owned(),
                JsonValue::String(pending.approval_id.to_string()),
            );
            vars.insert("decision".to_owned(), JsonValue::String(dec_enum.to_owned()));
            if let Some(n) = note {
                vars.insert("note".to_owned(), JsonValue::String(n.to_owned()));
            }
            let q = r#"
                mutation($taskId: ID!, $approvalId: ID!, $decision: ApprovalDecision!, $note: String) {
                    gap {
                        decideApproval(taskId: $taskId, approvalId: $approvalId, decision: $decision, note: $note) {
                            id
                            state
                            pendingApproval { id action summary sideEffect expiresAt }
                            updatedAt
                            lastSeq
                        }
                    }
                }
            "#;
            let req = GraphqlRequest {
                query: Some(q.to_owned()),
                operation_name: None,
                variables: vars,
                extensions: JsonMap::new(),
            };
            let resp = self.engine.execute(ctx, req).await;
            if let Some(first_err) = resp.errors.into_iter().next() {
                return Err(first_err);
            }
            let mut out = resp
                .data
                .as_ref()
                .and_then(|d| d.get("gap"))
                .and_then(|g| g.get("decideApproval"))
                .cloned()
                .unwrap_or(JsonValue::Null);
            if let Some(proof) = resp.extensions.get("gap").and_then(|g| g.get("approvalProof")) {
                if let Some(obj) = out.as_object_mut() {
                    obj.insert("approvalProof".to_owned(), proof.clone());
                    if !pending.idempotency_key.is_empty() {
                        obj.insert(
                            "idempotencyKey".to_owned(),
                            JsonValue::String(pending.idempotency_key),
                        );
                    }
                }
            }
            Ok(out)
        })
    }

    fn submit<'a>(
        &'a self,
        ctx: &'a RequestContext,
        input: &'a JsonMap<String, JsonValue>,
    ) -> BoxFuture<'a, GapResult<JsonValue>> {
        Box::pin(async move {
            let mut vars = JsonMap::new();
            vars.insert("input".to_owned(), JsonValue::Object(input.clone()));
            let q = r#"
                mutation($input: SubmitTaskInput!) {
                    gap {
                        submitTask(input: $input) {
                            id
                            contextId
                            state
                            strategy
                            steps { id state result error { code message retryable } }
                            createdAt
                            updatedAt
                            lastSeq
                        }
                    }
                }
            "#;
            let data = self.exec_doc(ctx, q, vars).await?;
            Ok(data
                .get("gap")
                .and_then(|g| g.get("submitTask"))
                .cloned()
                .unwrap_or(JsonValue::Null))
        })
    }
}

// ── Shared GAP HTTP Gateway Container ────────────────────────────────

pub(crate) fn omni_runtime_profile() -> RuntimeProfile {
    RuntimeProfile {
        profile: A2aRuntimeProfile::Lite,
        execution_class: ExecutionClass::Hybrid,
        locality: LocalityClass::LocalOnly,
        cost_tier: CostTier::Free,
        latency_slo_ms: None,
        reliability_bps: None,
        capabilities: RuntimeCapabilities {
            streaming: true,
            resumable_tasks: true,
            artifact_refs: true,
            tool_calling: true,
            structured_output: true,
            max_context_tokens: None,
            recommended_chunk_tokens: None,
        },
        extensions: vec![
            GAP_TRACE_EXT_URI.to_owned(),
            GAP_RUNTIME_PROFILE_EXT_URI.to_owned(),
        ],
        notes: Some(
            "Local-first Omni Music GAP hub (deterministic GAP-QL and AI Librarian)".to_owned(),
        ),
    }
}

pub struct GapHttpGateway {
    pub engine: Arc<OmniGapEngine>,
    pub handles: Arc<OmniRuntimeHandles>,
    pub metrics: Arc<TransportMetrics>,
    pub mcp: Arc<McpFacade>,
    pub agui: Arc<AgUiFacade>,
    pub a2a: Arc<A2aFacade<OmniA2aTaskBackend, OmniGapEngine>>,
    pub peer: Arc<OmniPeerGateway>,
    pub redactor: Arc<Redactor>,
    pub a2a_card_config: gap_a2a::AgentCardConfig,
    pub draining: Arc<AtomicBool>,
    pub clock: Arc<dyn Clock>,
}

/// Computes dynamic `allowed_origins` for [`McpFacade`] (DNS rebinding protection):
///
/// - When `lan == false` and neither `OMNI_ALLOWED_ORIGINS` nor `extra_origins` is set, returns
///   `Vec::new()`, delegating to `gap-mcp`'s built-in loopback check (matching any ephemeral
///   `127.0.0.1:<port>`, `localhost:<port>`, `[::1]:<port>`).
/// - When `lan == true` or custom origins are configured, populates exact loopback + detected
///   `lan_ip` + `OMNI_ALLOWED_ORIGINS` + `extra_origins`.
#[must_use]
pub fn resolve_mcp_allowed_origins(
    port: u16,
    lan: bool,
    lan_ip: Option<&str>,
    extra_origins: &[String],
) -> Vec<String> {
    let mut env_origins: Vec<String> = std::env::var("OMNI_ALLOWED_ORIGINS")
        .ok()
        .map(|raw| {
            raw.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();

    let needs_explicit = lan || !env_origins.is_empty() || !extra_origins.is_empty();
    if !needs_explicit {
        return Vec::new();
    }

    let mut origins = vec![
        format!("http://127.0.0.1:{port}"),
        format!("http://localhost:{port}"),
        format!("http://[::1]:{port}"),
        "http://127.0.0.1".to_owned(),
        "http://localhost".to_owned(),
        "http://[::1]".to_owned(),
        "http://localhost:5173".to_owned(),
        "http://127.0.0.1:5173".to_owned(),
        "http://localhost:1420".to_owned(),
        "http://127.0.0.1:1420".to_owned(),
        "tauri://localhost".to_owned(),
        "http://tauri.localhost".to_owned(),
        "https://tauri.localhost".to_owned(),
    ];
    if let Some(ip) = lan_ip.map(str::trim).filter(|s| !s.is_empty()) {
        origins.push(format!("http://{ip}:{port}"));
        origins.push(format!("http://{ip}"));
        origins.push(format!("https://{ip}:{port}"));
    }
    origins.append(&mut env_origins);
    for o in extra_origins {
        let trimmed = o.trim();
        if !trimmed.is_empty() && !origins.iter().any(|existing| existing == trimmed) {
            origins.push(trimmed.to_owned());
        }
    }
    origins
}

impl GapHttpGateway {
    pub fn new(
        engine: Arc<OmniGapEngine>,
        handles: Arc<OmniRuntimeHandles>,
        port: u16,
        lan: bool,
        lan_ip: Option<&str>,
        extra_origins: &[String],
    ) -> Result<Self, String> {
        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        let metrics = Arc::new(TransportMetrics::new());
        engine.set_runtime_handles(Arc::downgrade(&handles));

        let allowed_origins = resolve_mcp_allowed_origins(port, lan, lan_ip, extra_origins);
        let mcp_tasks = Arc::new(OmniMcpTaskBackend::new(Arc::clone(&engine)));
        let mcp_vis = Arc::new(OmniMcpVisibility::new(engine.policy()));
        let mcp = McpFacade::builder(Arc::clone(&engine) as Arc<dyn GraphqlEngine>)
            .tasks(mcp_tasks)
            .visibility(mcp_vis)
            .config(omni_mcp_facade_config(allowed_origins))
            .limits(engine.limits_config())
            .build()
            .map_err(|e| format!("Failed to construct McpFacade: {e}"))?;

        let redactor = engine.redactor();
        let agui = AgUiFacade::new(Arc::clone(&engine) as Arc<dyn GraphqlEngine>)
            .with_discovery(Arc::clone(&engine) as Arc<dyn gap_core::traits::DiscoveryService>)
            .with_secret_redactor(Arc::clone(&redactor))
            .with_limits(engine.limits_config())
            .with_config(AgUiConfig {
                spotlight: true,
                spotlight_t1: false,
                ..AgUiConfig::default()
            });

        let a2a_backend = Arc::new(OmniA2aTaskBackend::new(
            Arc::clone(&engine),
            Arc::clone(&handles),
            Arc::clone(&clock),
        ));
        let default_a2a = A2aFacadeConfig::default();
        let mut a2a_card = default_a2a.card;
        a2a_card.name = "Omni Music AI Librarian".to_owned();
        a2a_card.description =
            "Omni Music local-first Graph Agent Protocol gateway and AI Librarian".to_owned();
        let mut interfaces = vec![
            AgentInterface {
                url: format!("http://127.0.0.1:{port}"),
                protocol_binding: AgentProtocolBinding::HttpJson,
                protocol_version: A2A_PROTOCOL_VERSION.to_owned(),
                tenant: None,
            },
            AgentInterface {
                url: format!("http://127.0.0.1:{port}/a2a"),
                protocol_binding: AgentProtocolBinding::JsonRpc,
                protocol_version: A2A_PROTOCOL_VERSION.to_owned(),
                tenant: None,
            },
        ];
        if lan {
            if let Some(ip) = lan_ip.map(str::trim).filter(|s| !s.is_empty()) {
                interfaces.push(AgentInterface {
                    url: format!("http://{ip}:{port}"),
                    protocol_binding: AgentProtocolBinding::HttpJson,
                    protocol_version: A2A_PROTOCOL_VERSION.to_owned(),
                    tenant: None,
                });
                interfaces.push(AgentInterface {
                    url: format!("http://{ip}:{port}/a2a"),
                    protocol_binding: AgentProtocolBinding::JsonRpc,
                    protocol_version: A2A_PROTOCOL_VERSION.to_owned(),
                    tenant: None,
                });
            }
        }
        a2a_card.supported_interfaces = interfaces;
        let a2a_card_config = a2a_card.clone();
        let a2a_cfg = A2aFacadeConfig {
            node_id: OMNI_NODE_ID.to_owned(),
            max_hops: OMNI_MAX_HOPS,
            card: a2a_card,
            card_signing: Some((
                "omni-music-ed25519-1".to_owned(),
                engine.stores().approval_signing_key.clone(),
            )),
            ..default_a2a
        };
        let a2a = A2aFacade::new(
            a2a_cfg,
            a2a_backend,
            Arc::clone(&engine),
            Arc::clone(&clock),
        )
        .with_runtime_profile(omni_runtime_profile())
        .with_fleet_introspection(FleetIntrospectionPolicy::disabled())
        .with_redactor(Arc::clone(&redactor));
        let peer = Arc::new(OmniPeerGateway::new(
            Arc::clone(&engine),
            Arc::clone(&handles),
            Arc::clone(&clock),
            handles.is_federation_inbound_enabled(),
            handles.federation_peer_token().as_deref(),
        ));

        Ok(Self {
            engine,
            handles,
            metrics,
            mcp: Arc::new(mcp),
            agui: Arc::new(agui),
            a2a: Arc::new(a2a),
            peer,
            redactor,
            a2a_card_config,
            draining: Arc::new(AtomicBool::new(false)),
            clock,
        })
    }

    /// Builds an [`AgentCard`] from the pinned snapshot carrying the zero-fingerprint `lite`
    /// [`RuntimeProfile`] extension and attaches a FIPS 204 `ML-DSA-65` JWS signature (`ADR-041`,
    /// `ADR-060`, `SEC-113`).
    pub fn build_pqc_signed_agent_card(
        &self,
        kid: &str,
        pqc_key: &MlDsa65SigningKey,
    ) -> GapResult<AgentCard> {
        let snap = self.engine.pin_snapshot();
        build_agent_card_with_profile_and_redactor(
            &snap,
            &self.a2a_card_config,
            Some(&omni_runtime_profile()),
            &A2aSectionConfig::default(),
            None,
            Some((kid, pqc_key)),
            &self.redactor,
            |_| true,
        )
    }

    #[must_use]
    pub fn matches_module_prefix(&self, path: &str) -> bool {
        let modules: [&dyn HttpModule; 3] = [&*self.mcp, &*self.agui, &*self.a2a];
        modules.iter().any(|m| {
            m.mount_prefixes()
                .iter()
                .any(|p| path_matches_prefix(path, p))
        })
    }

    pub async fn handle_module_exchange(
        &self,
        req: Request<Body>,
        caller: OmniCallerCtx,
        paired_device_id: Option<&str>,
        chat_limiter: &Mutex<crate::pairing::IpRateLimiter>,
        heavy_limiter: &Mutex<crate::pairing::IpRateLimiter>,
    ) -> Response<Body> {
        let started = Instant::now();
        let _in_flight = self.metrics.track_in_flight();
        let request_id = resolve_request_id(req.headers());
        let trace = resolve_trace_context(req.headers());
        let path = req.uri().path().to_owned();

        let target: Arc<dyn HttpModule> = if self
            .mcp
            .mount_prefixes()
            .iter()
            .any(|p| path_matches_prefix(&path, p))
        {
            Arc::clone(&self.mcp) as Arc<dyn HttpModule>
        } else if self
            .agui
            .mount_prefixes()
            .iter()
            .any(|p| path_matches_prefix(&path, p))
        {
            Arc::clone(&self.agui) as Arc<dyn HttpModule>
        } else {
            Arc::clone(&self.a2a) as Arc<dyn HttpModule>
        };

        let is_agent_module = matches!(target.module_name(), "mcp" | "gap-a2a" | "a2a");
        let mut ctx = self.engine.build_request_context(&caller, is_agent_module);
        ctx.trace = trace;
        if let Err(err) = apply_inbound_peer_hop_headers(&mut ctx, req.headers()) {
            let resp = build_gap_error_http(
                StatusCode::BAD_REQUEST,
                err,
                &request_id,
                Some(&*self.redactor),
            );
            self.metrics
                .observe_request(RouteLabel::Module, resp.status().as_u16(), started.elapsed());
            return resp;
        }
        if let Some(dev_id) = paired_device_id.filter(|s| !s.is_empty()) {
            ctx.principal.attrs.insert(
                "paired_device_id".to_owned(),
                AttrValue::Text(dev_id.to_owned()),
            );
        }

        let (parts, body) = req.into_parts();
        let body_bytes = match read_body_bounded(body, MAX_MODULE_BODY_BYTES).await {
            Ok(b) => b,
            Err((code, err)) => {
                let status =
                    StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST);
                let resp = build_gap_error_http(status, err, &request_id, Some(&*self.redactor));
                self.metrics
                    .observe_request(RouteLabel::Module, resp.status().as_u16(), started.elapsed());
                return resp;
            }
        };

        if !body_bytes.is_empty() {
            if let Ok(json_body) = serde_json::from_slice::<JsonValue>(&body_bytes) {
                if let Err(err) =
                    sanitize_json_args_c1_c2(&caller, is_agent_module, json_body.clone())
                {
                    let resp = build_gap_error_http(
                        StatusCode::FORBIDDEN,
                        err,
                        &request_id,
                        Some(&*self.redactor),
                    );
                    self.metrics.observe_request(
                        RouteLabel::Module,
                        resp.status().as_u16(),
                        started.elapsed(),
                    );
                    return resp;
                }

                if target.module_name() == "ag-ui"
                    && parts.method == axum::http::Method::POST
                    && (path == "/ag-ui" || path == "/ag-ui/")
                    && should_route_agui_to_librarian_chat(&json_body)
                {
                    return execute_ag_ui_chat_sse(
                        Arc::clone(&self.engine),
                        Arc::clone(&self.handles),
                        Arc::clone(&self.metrics),
                        Arc::clone(&self.redactor),
                        caller,
                        &parts.headers,
                        json_body,
                        chat_limiter,
                        started,
                    )
                    .await;
                }

                if caller.permission != "write" {
                    let (rl_query, rl_vars): (Option<String>, Option<JsonMap<String, JsonValue>>) =
                        if target.module_name() == "mcp"
                            && json_body.get("method").and_then(JsonValue::as_str)
                                == Some("tools/call")
                        {
                            let tool_name = json_body
                                .get("params")
                                .and_then(|p| p.get("name"))
                                .and_then(JsonValue::as_str)
                                .unwrap_or("");
                            if matches!(tool_name, "gap_query" | "gap_mutate") {
                                let t_args = json_body.get("params").and_then(|p| p.get("arguments"));
                                let q = t_args
                                    .and_then(|a| a.get("query"))
                                    .and_then(JsonValue::as_str)
                                    .map(str::to_owned);
                                let vars = t_args
                                    .and_then(|a| a.get("variables"))
                                    .and_then(JsonValue::as_object)
                                    .cloned();
                                (q, vars)
                            } else {
                                (None, None)
                            }
                        } else if matches!(target.module_name(), "gap-a2a" | "a2a") {
                            let path_is_send = parts.uri.path().contains("message:send")
                                || parts.uri.path().contains("message:stream")
                                || parts.uri.path().contains("message%3Asend")
                                || parts.uri.path().contains("message%3Astream");
                            let method_is_send = |obj: &JsonValue| {
                                obj.get("method")
                                    .and_then(JsonValue::as_str)
                                    .is_some_and(|m| {
                                        matches!(
                                            m,
                                            "message/send"
                                                | "message/stream"
                                                | "SendMessage"
                                                | "SendStreamingMessage"
                                        )
                                    })
                            };
                            let is_send = path_is_send
                                || method_is_send(&json_body)
                                || json_body
                                    .as_array()
                                    .is_some_and(|items| items.iter().any(method_is_send));
                            if is_send {
                                (Some("agentChat".to_owned()), None)
                            } else {
                                (None, None)
                            }
                        } else {
                            (None, None)
                        };

                    if rl_query.is_some() {
                        if let Some(rl_resp) = check_graphql_or_chat_rate_limit(
                            rl_query.as_deref(),
                            rl_vars.as_ref(),
                            &caller,
                            caller.client_ip,
                            chat_limiter,
                            heavy_limiter,
                        ) {
                            self.metrics.observe_request(
                                RouteLabel::Module,
                                rl_resp.status().as_u16(),
                                started.elapsed(),
                            );
                            return rl_resp;
                        }
                    }
                }
            }
        }

        // SEC-011: never expose raw bearer tokens, API keys, or cookies to protocol facades.
        let mut exchange_headers = Vec::with_capacity(parts.headers.len());
        for (name, val) in &parts.headers {
            let n = name.as_str();
            if n.eq_ignore_ascii_case("authorization")
                || n.eq_ignore_ascii_case("x-api-key")
                || n.eq_ignore_ascii_case("cookie")
            {
                continue;
            }
            if let Ok(v) = val.to_str() {
                exchange_headers.push((n.to_owned(), v.to_owned()));
            }
        }

        let exchange = HttpExchangeRequest {
            method: parts.method.as_str().to_owned(),
            path: parts.uri.path().to_owned(),
            query: parts.uri.query().map(str::to_owned),
            headers: exchange_headers,
            body: body_bytes.to_vec(),
        };

        let is_agent_card_get =
            parts.method == axum::http::Method::GET && path == "/.well-known/agent-card.json";
        let result = scope_caller_ctx(caller, target.handle(&ctx, exchange)).await;
        let resp = match result {
            Ok(mut out) => {
                if is_agent_card_get && out.status == 200 {
                    if let Ok(raw_str) = std::str::from_utf8(&out.body) {
                        if let Ok(parsed_val) = GapJsonValue::parse(raw_str) {
                            if let Ok(mut card) = AgentCard::from_json_value(&parsed_val) {
                                if let Ok(pqc_sig) = sign_agent_card_mldsa65(
                                    &card,
                                    "omni-music-mldsa65-1",
                                    &self.engine.stores().a2a_pqc_signing_key,
                                ) {
                                    card.signatures.push(pqc_sig);
                                    out.body = card.to_json_value().to_jcs_string().into_bytes();
                                    let new_len = out.body.len().to_string();
                                    let mut updated_cl = false;
                                    for (k, v) in &mut out.headers {
                                        if k.eq_ignore_ascii_case("content-length") {
                                            *v = new_len.clone();
                                            updated_cl = true;
                                        }
                                    }
                                    if !updated_cl {
                                        out.headers.push(("content-length".to_owned(), new_len));
                                    }
                                }
                            }
                        }
                    }
                }
                let status = StatusCode::from_u16(out.status)
                    .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
                let mut builder = Response::builder().status(status);
                builder = builder.header("x-request-id", &request_id);
                for (k, v) in out.headers {
                    if let (Ok(hk), Ok(hv)) = (
                        HeaderName::from_bytes(k.as_bytes()),
                        HeaderValue::from_str(&v),
                    ) {
                        builder = builder.header(hk, hv);
                    }
                }
                builder
                    .body(Body::from(out.body))
                    .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
            }
            Err(err) => {
                let status = http_status_for_gap_error(err.code());
                build_gap_error_http(status, err, &request_id, Some(&*self.redactor))
            }
        };
        self.metrics
            .observe_request(RouteLabel::Module, resp.status().as_u16(), started.elapsed());
        resp
    }
}

use axum::response::IntoResponse;

fn build_gap_errors_http(
    status: StatusCode,
    errors: Vec<GapError>,
    request_id: &str,
    redactor: Option<&Redactor>,
) -> Response<Body> {
    let body = serialize_errors_envelope_with_redactor(errors, request_id, redactor);
    let mut resp = Response::new(Body::from(body));
    *resp.status_mut() = status;
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(CONTENT_TYPE_APPLICATION_JSON),
    );
    if let Ok(v) = HeaderValue::from_str(request_id) {
        resp.headers_mut().insert("x-request-id", v);
    }
    resp
}

fn build_gap_error_http(
    status: StatusCode,
    error: GapError,
    request_id: &str,
    redactor: Option<&Redactor>,
) -> Response<Body> {
    build_gap_errors_http(status, vec![error], request_id, redactor)
}

pub fn check_graphql_or_chat_rate_limit(
    query_text: Option<&str>,
    variables: Option<&JsonMap<String, JsonValue>>,
    caller: &OmniCallerCtx,
    client_ip: std::net::IpAddr,
    chat_limiter: &std::sync::Mutex<crate::pairing::IpRateLimiter>,
    heavy_limiter: &std::sync::Mutex<crate::pairing::IpRateLimiter>,
) -> Option<Response<Body>> {
    if caller.permission == "write" {
        return None;
    }
    static LAST_GQL_CHAT_SWEEP: std::sync::OnceLock<Mutex<Instant>> = std::sync::OnceLock::new();
    static LAST_GQL_HEAVY_SWEEP: std::sync::OnceLock<Mutex<Instant>> = std::sync::OnceLock::new();

    let text = query_text.unwrap_or("");
    if text.contains("agentChat") || text.contains("agent_chat") {
        if let Err(retry_after) =
            check_ip_limiter_local(chat_limiter, &LAST_GQL_CHAT_SWEEP, client_ip)
        {
            return Some(build_gap_error_http(
                StatusCode::TOO_MANY_REQUESTS,
                GapError::new(
                    ErrorCode::RateLimited,
                    format!(
                        "429: Chat rate limit exceeded. Try again after {}s",
                        retry_after.as_secs()
                    ),
                ),
                "",
                None,
            ));
        }
        return None;
    }

    let is_heavy_global = (text.contains("globalSearch") || text.contains("global_search"))
        && variables
            .and_then(|v| v.get("source"))
            .and_then(JsonValue::as_str)
            != Some("library");
    let is_heavy = text.contains("searchYoutube")
        || text.contains("youtubeMix")
        || text.contains("youtubePlaylist")
        || text.contains("fetchLyrics")
        || text.contains("analyzeTrack")
        || text.contains("analyzeEq")
        || is_heavy_global;
    if is_heavy {
        if let Err(retry_after) =
            check_ip_limiter_local(heavy_limiter, &LAST_GQL_HEAVY_SWEEP, client_ip)
        {
            return Some(build_gap_error_http(
                StatusCode::TOO_MANY_REQUESTS,
                GapError::new(
                    ErrorCode::RateLimited,
                    format!(
                        "429: Rate limit exceeded for heavy operation. Try again after {}s",
                        retry_after.as_secs()
                    ),
                ),
                "",
                None,
            ));
        }
    }
    None
}

fn check_ip_limiter_local(
    limiter_lock: &Mutex<crate::pairing::IpRateLimiter>,
    last_sweep: &std::sync::OnceLock<Mutex<Instant>>,
    ip: std::net::IpAddr,
) -> Result<(), std::time::Duration> {
    let mut limiter = limiter_lock.lock().unwrap_or_else(|e| e.into_inner());
    let should_sweep = if limiter.len() > 256 {
        true
    } else {
        let sweep_lock = last_sweep.get_or_init(|| Mutex::new(Instant::now()));
        let mut last = sweep_lock.lock().unwrap_or_else(|e| e.into_inner());
        if last.elapsed() >= std::time::Duration::from_secs(60) {
            *last = Instant::now();
            true
        } else {
            false
        }
    };
    if should_sweep {
        limiter.sweep();
    }
    limiter.check_and_record(ip)
}

fn is_value_all_null(v: &JsonValue) -> bool {
    match v {
        JsonValue::Null => true,
        JsonValue::Object(map) => map.values().all(is_value_all_null),
        _ => false,
    }
}

fn response_all_data_null_or_absent(resp: &GraphqlResponse) -> bool {
    match &resp.data {
        None => true,
        Some(v) => is_value_all_null(v),
    }
}

fn http_status_for_gap_error(code: ErrorCode) -> StatusCode {
    match code {
        ErrorCode::HopLimit | ErrorCode::LoopDetected => StatusCode::LOOP_DETECTED,
        other => status_for_error(other),
    }
}

/// Parses optional peer forwarding headers (`x-gap-hop`, `x-gap-trace-path`) onto `ctx` (`INV-20`).
pub fn apply_inbound_peer_hop_headers(
    ctx: &mut RequestContext,
    headers: &HeaderMap,
) -> Result<(), GapError> {
    if let Some(raw_hop) = headers.get(SCOPE_HOP_HEADER) {
        let s = raw_hop.to_str().map_err(|_| {
            GapError::new(
                ErrorCode::ValidationError,
                "invalid x-gap-hop header: expected non-negative integer",
            )
        })?;
        let parsed = s.trim().parse::<u64>().map_err(|_| {
            GapError::new(
                ErrorCode::ValidationError,
                "invalid x-gap-hop header: expected non-negative integer",
            )
        })?;
        ctx.hop = u8::try_from(parsed).unwrap_or(u8::MAX);
    }
    if let Some(raw_path) = headers.get(SCOPE_TRACE_PATH_HEADER) {
        let s = raw_path.to_str().map_err(|_| {
            GapError::new(
                ErrorCode::ValidationError,
                "invalid x-gap-trace-path header: expected UTF-8 string",
            )
        })?;
        let segments: Vec<&str> = s
            .split(',')
            .map(str::trim)
            .filter(|seg| !seg.is_empty())
            .collect();
        if segments.len() > 32 || segments.iter().any(|seg| seg.len() > 128) {
            return Err(GapError::new(
                ErrorCode::ValidationError,
                "invalid x-gap-trace-path header: exceeds bounds",
            ));
        }
        for seg in segments {
            if !ctx.trace.path.iter().any(|existing| existing == seg) {
                ctx.trace.path.push(seg.to_owned());
            }
        }
    }
    Ok(())
}

fn status_for_graphql_response(resp: &GraphqlResponse, media: NegotiatedMedia) -> StatusCode {
    if resp.errors.is_empty() {
        return StatusCode::OK;
    }
    if response_all_data_null_or_absent(resp) {
        if resp
            .errors
            .iter()
            .all(|e| matches!(e.code(), ErrorCode::HopLimit | ErrorCode::LoopDetected))
        {
            return StatusCode::LOOP_DETECTED;
        }
        if resp
            .errors
            .iter()
            .all(|e| e.code() == ErrorCode::Unauthenticated)
        {
            return StatusCode::UNAUTHORIZED;
        }
        if resp.errors.iter().all(|e| e.code() == ErrorCode::Forbidden) {
            return StatusCode::FORBIDDEN;
        }
        if media == NegotiatedMedia::GraphqlResponseJson
            && resp.errors.iter().all(|e| {
                matches!(
                    e.code(),
                    ErrorCode::ParseError | ErrorCode::ValidationError | ErrorCode::UnknownField
                )
            })
        {
            return StatusCode::BAD_REQUEST;
        }
    }
    StatusCode::OK
}

/// Handles `POST /graphql`.
#[allow(clippy::too_many_arguments)]
pub async fn handle_graphql_http(
    gateway: Arc<GapHttpGateway>,
    mut caller: OmniCallerCtx,
    headers: HeaderMap,
    body: Body,
    chat_limiter: &Mutex<crate::pairing::IpRateLimiter>,
    heavy_limiter: &Mutex<crate::pairing::IpRateLimiter>,
) -> Response<Body> {
    let started = Instant::now();
    let _in_flight = gateway.metrics.track_in_flight();
    let request_id = resolve_request_id(&headers);
    let trace = resolve_trace_context(&headers);
    if let Some(tok) = extract_room_member_token(&headers, None) {
        register_room_member_token(&gateway.redactor, &gateway.engine, &tok);
        caller.room_member_token = Some(tok);
    }

    let media = match negotiate_accept(&headers, RouteLabel::Graphql) {
        Ok(m) => m,
        Err(err) => {
            let resp = build_gap_error_http(
                StatusCode::NOT_ACCEPTABLE,
                err,
                &request_id,
                Some(&*gateway.redactor),
            );
            gateway
                .metrics
                .observe_request(RouteLabel::Graphql, resp.status().as_u16(), started.elapsed());
            return resp;
        }
    };

    if let Err(err) = check_post_content_type(&headers) {
        let resp = build_gap_error_http(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            err,
            &request_id,
            Some(&*gateway.redactor),
        );
        gateway
            .metrics
            .observe_request(RouteLabel::Graphql, resp.status().as_u16(), started.elapsed());
        return resp;
    }

    let bytes = match read_body_bounded(body, MAX_GRAPHQL_BODY_BYTES).await {
        Ok(b) => b,
        Err((413, err)) => {
            let resp = build_gap_error_http(
                StatusCode::PAYLOAD_TOO_LARGE,
                err,
                &request_id,
                Some(&*gateway.redactor),
            );
            gateway
                .metrics
                .observe_request(RouteLabel::Graphql, resp.status().as_u16(), started.elapsed());
            return resp;
        }
        Err((_, err)) => {
            let resp = build_gap_error_http(
                StatusCode::BAD_REQUEST,
                err,
                &request_id,
                Some(&*gateway.redactor),
            );
            gateway
                .metrics
                .observe_request(RouteLabel::Graphql, resp.status().as_u16(), started.elapsed());
            return resp;
        }
    };

    let parsed = match parse_post_json_body(&bytes, DEFAULT_MAX_JSON_DEPTH) {
        Ok(p) => p,
        Err(PipelineError::GraphqlRequest { status, errors }) => {
            let resp = build_gap_errors_http(
                status,
                errors,
                &request_id,
                Some(&*gateway.redactor),
            );
            gateway
                .metrics
                .observe_request(RouteLabel::Graphql, resp.status().as_u16(), started.elapsed());
            return resp;
        }
        Err(PipelineError::Transport { status, error, .. }) => {
            let resp =
                build_gap_error_http(status, error, &request_id, Some(&*gateway.redactor));
            gateway
                .metrics
                .observe_request(RouteLabel::Graphql, resp.status().as_u16(), started.elapsed());
            return resp;
        }
    };

    let resolved_apq_preview = if parsed.query.is_none() {
        gateway.engine.resolve_apq_query(parsed.extensions.as_ref())
    } else {
        None
    };
    let effective_query_preview = parsed.query.as_deref().or(resolved_apq_preview.as_deref());

    let sanitized_vars = match sanitize_graphql_inputs(
        &caller,
        false,
        effective_query_preview.unwrap_or(""),
        parsed
            .variables
            .as_ref()
            .map(|m| JsonValue::Object(m.clone())),
    ) {
        Ok(v) => Some(v),
        Err(err) => {
            let resp = build_gap_error_http(
                StatusCode::FORBIDDEN,
                err,
                &request_id,
                Some(&*gateway.redactor),
            );
            gateway
                .metrics
                .observe_request(RouteLabel::Graphql, resp.status().as_u16(), started.elapsed());
            return resp;
        }
    };

    if let Some(rl_resp) = check_graphql_or_chat_rate_limit(
        effective_query_preview,
        sanitized_vars.as_ref(),
        &caller,
        caller.client_ip,
        chat_limiter,
        heavy_limiter,
    ) {
        gateway
            .metrics
            .observe_request(RouteLabel::Graphql, rl_resp.status().as_u16(), started.elapsed());
        return rl_resp;
    }

    let mut ctx = gateway.engine.build_request_context(&caller, false);
    ctx.trace = trace;
    if let Err(err) = apply_inbound_peer_hop_headers(&mut ctx, &headers) {
        let resp = build_gap_error_http(
            StatusCode::BAD_REQUEST,
            err,
            &request_id,
            Some(&*gateway.redactor),
        );
        gateway.metrics.observe_request(
            RouteLabel::Graphql,
            resp.status().as_u16(),
            started.elapsed(),
        );
        return resp;
    }
    if let Some(idem) = headers
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Ok(key) = IdempotencyKey::new(idem) {
            ctx.idempotency_key = Some(key);
        }
    }

    let mut extensions = parsed.extensions.unwrap_or_default();
    if header_truthy(&headers, "x-gap-execution-receipt") {
        let gap_ext = extensions
            .entry("gap".to_owned())
            .or_insert_with(|| json!({}));
        if let Some(obj) = gap_ext.as_object_mut() {
            obj.insert("executionReceipt".to_owned(), JsonValue::Bool(true));
        }
    }

    let gql_req = GraphqlRequest {
        query: parsed.query,
        operation_name: parsed.operation_name,
        variables: sanitized_vars.unwrap_or_default(),
        extensions,
    };

    let resp = scope_caller_ctx(caller, gateway.engine.execute(&ctx, gql_req)).await;
    if let Some(rc_state) = resp
        .extensions
        .get("gap")
        .and_then(|g| g.get("responseCache"))
        .and_then(JsonValue::as_str)
    {
        match rc_state {
            "hit" => gateway.metrics.record_response_cache(ResponseCacheStatus::Hit),
            "miss" => gateway.metrics.record_response_cache(ResponseCacheStatus::Miss),
            _ => {}
        }
    }
    let status = status_for_graphql_response(&resp, media);

    let json_bytes = serde_json::to_vec(&resp)
        .unwrap_or_else(|_| br#"{"errors":[{"message":"serialization error"}]}"#.to_vec());
    let mut http_resp = Response::new(Body::from(json_bytes));
    *http_resp.status_mut() = status;
    http_resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(media.success_content_type()),
    );
    if let Ok(v) = HeaderValue::from_str(&request_id) {
        http_resp.headers_mut().insert("x-request-id", v);
    }

    gateway
        .metrics
        .observe_request(RouteLabel::Graphql, status.as_u16(), started.elapsed());
    http_resp
}

/// Handles `POST /graphql/stream` (`graphql-sse` v2.6.3 distinct-connections mode).
#[allow(clippy::too_many_arguments)]
pub async fn handle_graphql_stream_http(
    gateway: Arc<GapHttpGateway>,
    caller: OmniCallerCtx,
    headers: HeaderMap,
    body: Body,
    chat_limiter: &Mutex<crate::pairing::IpRateLimiter>,
    heavy_limiter: &Mutex<crate::pairing::IpRateLimiter>,
) -> Response<Body> {
    let started = Instant::now();
    let _in_flight = gateway.metrics.track_in_flight();
    let request_id = resolve_request_id(&headers);
    let trace = resolve_trace_context(&headers);

    if let Err(err) = check_post_content_type(&headers) {
        let resp = build_gap_error_http(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            err,
            &request_id,
            Some(&*gateway.redactor),
        );
        gateway.metrics.observe_request(
            RouteLabel::GraphqlStream,
            resp.status().as_u16(),
            started.elapsed(),
        );
        return resp;
    }

    let bytes = match read_body_bounded(body, MAX_GRAPHQL_BODY_BYTES).await {
        Ok(b) => b,
        Err((413, err)) => {
            let resp = build_gap_error_http(
                StatusCode::PAYLOAD_TOO_LARGE,
                err,
                &request_id,
                Some(&*gateway.redactor),
            );
            gateway.metrics.observe_request(
                RouteLabel::GraphqlStream,
                resp.status().as_u16(),
                started.elapsed(),
            );
            return resp;
        }
        Err((_, err)) => {
            let resp = build_gap_error_http(
                StatusCode::BAD_REQUEST,
                err,
                &request_id,
                Some(&*gateway.redactor),
            );
            gateway.metrics.observe_request(
                RouteLabel::GraphqlStream,
                resp.status().as_u16(),
                started.elapsed(),
            );
            return resp;
        }
    };

    let parsed = match parse_post_json_body(&bytes, DEFAULT_MAX_JSON_DEPTH) {
        Ok(p) => p,
        Err(PipelineError::GraphqlRequest { status, errors }) => {
            let resp = build_gap_errors_http(
                status,
                errors,
                &request_id,
                Some(&*gateway.redactor),
            );
            gateway.metrics.observe_request(
                RouteLabel::GraphqlStream,
                resp.status().as_u16(),
                started.elapsed(),
            );
            return resp;
        }
        Err(PipelineError::Transport { status, error, .. }) => {
            let resp =
                build_gap_error_http(status, error, &request_id, Some(&*gateway.redactor));
            gateway.metrics.observe_request(
                RouteLabel::GraphqlStream,
                resp.status().as_u16(),
                started.elapsed(),
            );
            return resp;
        }
    };

    let resolved_apq_preview = if parsed.query.is_none() {
        gateway.engine.resolve_apq_query(parsed.extensions.as_ref())
    } else {
        None
    };
    let effective_query_preview = parsed.query.as_deref().or(resolved_apq_preview.as_deref());

    let sanitized_vars = match sanitize_graphql_inputs(
        &caller,
        false,
        effective_query_preview.unwrap_or(""),
        parsed
            .variables
            .as_ref()
            .map(|m| JsonValue::Object(m.clone())),
    ) {
        Ok(v) => Some(v),
        Err(err) => {
            let resp = build_gap_error_http(
                StatusCode::FORBIDDEN,
                err,
                &request_id,
                Some(&*gateway.redactor),
            );
            gateway.metrics.observe_request(
                RouteLabel::GraphqlStream,
                resp.status().as_u16(),
                started.elapsed(),
            );
            return resp;
        }
    };

    if let Some(rl_resp) = check_graphql_or_chat_rate_limit(
        effective_query_preview,
        sanitized_vars.as_ref(),
        &caller,
        caller.client_ip,
        chat_limiter,
        heavy_limiter,
    ) {
        gateway.metrics.observe_request(
            RouteLabel::GraphqlStream,
            rl_resp.status().as_u16(),
            started.elapsed(),
        );
        return rl_resp;
    }

    let mut ctx = gateway.engine.build_request_context(&caller, false);
    ctx.trace = trace;
    if let Err(err) = apply_inbound_peer_hop_headers(&mut ctx, &headers) {
        let resp = build_gap_error_http(
            StatusCode::BAD_REQUEST,
            err,
            &request_id,
            Some(&*gateway.redactor),
        );
        gateway.metrics.observe_request(
            RouteLabel::GraphqlStream,
            resp.status().as_u16(),
            started.elapsed(),
        );
        return resp;
    }
    if let Some(idem) = headers
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Ok(key) = IdempotencyKey::new(idem) {
            ctx.idempotency_key = Some(key);
        }
    }

    let mut extensions = parsed.extensions.unwrap_or_default();
    if header_truthy(&headers, "x-gap-execution-receipt") {
        let gap_ext = extensions
            .entry("gap".to_owned())
            .or_insert_with(|| json!({}));
        if let Some(obj) = gap_ext.as_object_mut() {
            obj.insert("executionReceipt".to_owned(), JsonValue::Bool(true));
        }
    }

    let gql_req = GraphqlRequest {
        query: parsed.query,
        operation_name: parsed.operation_name,
        variables: sanitized_vars.unwrap_or_default(),
        extensions,
    };

    let (tx, rx) = mpsc::channel::<Bytes>(32);
    // Flush an initial SSE comment chunk immediately so WebKit/NSURLSession releases response headers
    // before the first Subscription event arrives.
    let _ = tx.try_send(Bytes::from_static(b": ok\n\n"));
    let cancel = CancellationToken::new();
    let cancel_child = cancel.clone();
    let engine = Arc::clone(&gateway.engine);
    let metrics = Arc::clone(&gateway.metrics);

    tokio::spawn(async move {
        let _sse_guard = metrics.track_sse_producer();
        let fut = scope_caller_ctx(caller, async move {
            let mut stream = engine.execute_stream(&ctx, gql_req);
            let mut keepalive = tokio::time::interval(std::time::Duration::from_secs(1));
            keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            keepalive.tick().await;
            loop {
                tokio::select! {
                    () = cancel_child.cancelled() => break,
                    _ = keepalive.tick() => {
                        if tx.send(Bytes::from_static(b": keepalive\n\n")).await.is_err() {
                            return;
                        }
                    }
                    next = stream.next() => {
                        let Some(resp) = next else { break; };
                        let frame_bytes = serde_json::to_vec(&resp).unwrap_or_else(|_| b"{}".to_vec());
                        if tx.send(format_sse_next(&frame_bytes)).await.is_err() {
                            return;
                        }
                    }
                }
            }
            let _ = tx.send(format_sse_complete()).await;
        });
        fut.await;
    });

    let mut resp = build_sse_response(SseStreamHandle {
        rx,
        cancel,
        admission: AdmissionGuard::none(),
    });
    if let Ok(v) = HeaderValue::from_str(&request_id) {
        resp.headers_mut().insert("x-request-id", v);
    }
    gateway
        .metrics
        .observe_request(RouteLabel::GraphqlStream, 200, started.elapsed());
    resp
}

// ── Live Streaming AG-UI Chat (`POST /ag-ui`) ────────────────────────

struct AgUiSseStream {
    rx: mpsc::Receiver<AgUiEvent>,
}

impl tokio_stream::Stream for AgUiSseStream {
    type Item = Result<Bytes, Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match self.rx.poll_recv(cx) {
            Poll::Ready(Some(ev)) => {
                let line = serde_json::to_string(&ev).unwrap_or_else(|_| "{}".to_owned());
                Poll::Ready(Some(Ok(Bytes::from(format!("data: {line}\n\n")))))
            }
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

fn extract_agui_message_text(content: &JsonValue) -> Option<String> {
    match content {
        JsonValue::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_owned())
            }
        }
        JsonValue::Array(parts) => {
            let mut combined = String::new();
            for part in parts {
                let text = part
                    .as_str()
                    .or_else(|| part.get("text").and_then(JsonValue::as_str));
                if let Some(t) = text.map(str::trim).filter(|s| !s.is_empty()) {
                    if !combined.is_empty() {
                        combined.push('\n');
                    }
                    combined.push_str(t);
                }
            }
            if combined.is_empty() {
                None
            } else {
                Some(combined)
            }
        }
        _ => None,
    }
}

fn extract_agui_user_prompt(body: &JsonValue) -> Option<String> {
    body.get("prompt")
        .or_else(|| body.get("message"))
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            body.get("messages").and_then(JsonValue::as_array).and_then(|arr| {
                arr.iter().rev().find_map(|m| {
                    let role = m.get("role").and_then(JsonValue::as_str).unwrap_or("");
                    if role == "user" {
                        m.get("content").and_then(extract_agui_message_text)
                    } else {
                        None
                    }
                })
            })
        })
}

fn should_route_agui_to_librarian_chat(body: &JsonValue) -> bool {
    let has_gapql = body
        .get("forwardedProps")
        .or_else(|| body.get("forwarded_props"))
        .and_then(|fp| fp.get("gapql"))
        .is_some_and(|v| !v.is_null());
    let has_resume = body
        .get("resume")
        .and_then(JsonValue::as_array)
        .is_some_and(|a| !a.is_empty());
    if has_gapql || has_resume {
        return false;
    }

    let has_prompt_or_message = body
        .get("prompt")
        .or_else(|| body.get("message"))
        .is_some_and(|v| !v.is_null());
    has_prompt_or_message || extract_agui_user_prompt(body).is_some()
}

fn extract_room_member_token(
    headers: &HeaderMap,
    body: Option<&JsonValue>,
) -> Option<String> {
    headers
        .get("x-omni-room-member-token")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            body.and_then(|b| {
                b.get("roomMemberToken")
                    .or_else(|| b.get("room_member_token"))
            })
            .and_then(JsonValue::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
        })
}

fn register_room_member_token(redactor: &Redactor, engine: &OmniGapEngine, token: &str) {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return;
    }
    redactor.register_secret(&gap_sec::vault::SecretString::from_slice(trimmed));
    crate::secrets::register_redactor_secret(trimmed);
    engine.register_secret(trimmed);
}

pub(crate) fn resolve_agui_chat_caller(
    mut caller: OmniCallerCtx,
    body: &JsonValue,
    redactor: &Redactor,
) -> Result<(OmniCallerCtx, Option<String>), GapError> {
    let raw_dev = caller.paired_device_id.clone().or_else(|| {
        body.get("deviceId")
            .or_else(|| body.get("device_id"))
            .and_then(JsonValue::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    });
    let resolved_dev = crate::db::resolve_chat_caller_device(
        raw_dev.as_deref(),
        Some(&caller.permission),
    )
    .map_err(|msg| {
        GapError::new(
            ErrorCode::Forbidden,
            redactor.redact_error_message(&crate::secrets::redact_secret_text(&msg)),
        )
    })?
    .to_owned();
    if !caller.is_desktop_ipc
        && caller.paired_device_id.is_none()
        && !resolved_dev.is_empty()
        && !resolved_dev.eq_ignore_ascii_case("desktop")
        && resolved_dev != "anonymous"
    {
        caller.paired_device_id = Some(resolved_dev);
    }
    Ok((caller, raw_dev))
}

#[allow(clippy::too_many_arguments)]
async fn execute_ag_ui_chat_sse(
    engine: Arc<OmniGapEngine>,
    handles: Arc<OmniRuntimeHandles>,
    metrics: Arc<TransportMetrics>,
    redactor: Arc<Redactor>,
    caller: OmniCallerCtx,
    headers: &HeaderMap,
    body: JsonValue,
    chat_limiter: &Mutex<crate::pairing::IpRateLimiter>,
    started: Instant,
) -> Response<Body> {
    let request_id = resolve_request_id(headers);

    if caller.permission != "write" {
        static LAST_AGUI_CHAT_SWEEP: std::sync::OnceLock<Mutex<Instant>> =
            std::sync::OnceLock::new();
        if let Err(retry_after) =
            check_ip_limiter_local(chat_limiter, &LAST_AGUI_CHAT_SWEEP, caller.client_ip)
        {
            let resp = build_gap_error_http(
                StatusCode::TOO_MANY_REQUESTS,
                GapError::new(
                    ErrorCode::RateLimited,
                    format!(
                        "429: Chat rate limit exceeded. Try again after {}s",
                        retry_after.as_secs()
                    ),
                ),
                &request_id,
                Some(&*redactor),
            );
            metrics.observe_request(RouteLabel::Module, resp.status().as_u16(), started.elapsed());
            return resp;
        }
    }

    let prompt = extract_agui_user_prompt(&body).unwrap_or_default();

    if prompt.trim().is_empty() {
        let resp = build_gap_error_http(
            StatusCode::BAD_REQUEST,
            GapError::new(
                ErrorCode::ValidationError,
                "Empty prompt: provide a non-empty 'prompt' or 'message' field.",
            ),
            &request_id,
            Some(&*redactor),
        );
        metrics.observe_request(RouteLabel::Module, resp.status().as_u16(), started.elapsed());
        return resp;
    }

    let session_id = body
        .get("sessionId")
        .or_else(|| body.get("session_id"))
        .or_else(|| body.get("threadId"))
        .or_else(|| body.get("thread_id"))
        .and_then(JsonValue::as_str)
        .unwrap_or("")
        .to_owned();

    let context_json = body
        .get("contextJson")
        .or_else(|| body.get("context_json"))
        .and_then(|v| match v {
            JsonValue::String(s) => Some(s.clone()),
            JsonValue::Null => None,
            other => Some(other.to_string()),
        })
        .or_else(|| {
            body.get("context")
                .filter(|v| !v.is_null())
                .map(|v| match v {
                    JsonValue::String(s) => s.clone(),
                    other => other.to_string(),
                })
        });

    let agent_model = body
        .get("agentModel")
        .or_else(|| body.get("agent_model"))
        .or_else(|| body.get("model"))
        .and_then(JsonValue::as_str)
        .unwrap_or("")
        .to_owned();

    let api_base_url = body
        .get("apiBaseUrl")
        .or_else(|| body.get("api_base_url"))
        .and_then(JsonValue::as_str)
        .unwrap_or("")
        .to_owned();

    let api_key = body
        .get("apiKey")
        .or_else(|| body.get("api_key"))
        .and_then(JsonValue::as_str)
        .unwrap_or("")
        .to_owned();

    let clarification_auto = body
        .get("clarificationAuto")
        .or_else(|| body.get("clarification_auto"))
        .or_else(|| body.get("nonInteractive"))
        .or_else(|| body.get("non_interactive"))
        .and_then(JsonValue::as_bool)
        .unwrap_or(false)
        || body
            .get("clarificationMode")
            .or_else(|| body.get("clarification_mode"))
            .and_then(JsonValue::as_str)
            .is_some_and(|m| m.trim().eq_ignore_ascii_case("auto"));

    let target_device_id = body
        .get("targetDeviceId")
        .or_else(|| body.get("target_device_id"))
        .or_else(|| {
            body.get("forwardedProps").and_then(|fp| {
                fp.get("targetDeviceId")
                    .or_else(|| fp.get("target_device_id"))
            })
        })
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let (mut caller, device_id) = match resolve_agui_chat_caller(caller, &body, &redactor) {
        Ok(res) => res,
        Err(err) => {
            let resp = build_gap_error_http(
                StatusCode::FORBIDDEN,
                err,
                &request_id,
                Some(&*redactor),
            );
            metrics.observe_request(RouteLabel::Module, resp.status().as_u16(), started.elapsed());
            return resp;
        }
    };
    if let Some(tok) = extract_room_member_token(headers, Some(&body)) {
        register_room_member_token(&redactor, &engine, &tok);
        caller.room_member_token = Some(tok);
    }

    let (tx, rx) = mpsc::channel::<AgUiEvent>(64);
    let metrics_task = Arc::clone(&metrics);
    let redactor_task = Arc::clone(&redactor);
    let thread_id_for_err = if session_id.trim().is_empty() {
        "omni-a2a-default-session".to_owned()
    } else {
        session_id.clone()
    };

    tokio::spawn(async move {
        let _sse_guard = metrics_task.track_sse_producer();
        let input = crate::agent::AgentChatInput {
            session_id,
            prompt,
            context_json,
            agent_model,
            api_base_url,
            api_key,
            device_id,
            target_device_id,
            caller,
            clarification_auto,
        };
        if let Err(err) =
            crate::agent::agent_chat_with_gap(handles, engine, input, Some(tx.clone())).await
        {
            let now_ms = SystemClock.unix_millis().max(0) as u64;
            let scrubbed_err =
                crate::secrets::redact_secret_text(&redactor_task.redact_error_message(&err));
            let _ = tx
                .send(AgUiEvent::run_error(
                    scrubbed_err.clone(),
                    if scrubbed_err.starts_with("403") {
                        "GAP_FORBIDDEN"
                    } else {
                        "AGENT_ERROR"
                    },
                    Some(now_ms),
                ))
                .await;
            let _ = tx
                .send(AgUiEvent::run_finished(
                    thread_id_for_err,
                    format!("run-err-{}", uuid::Uuid::new_v4()),
                    RunOutcome::Success,
                    None,
                    Some(now_ms),
                ))
                .await;
        }
    });

    let body_stream = Body::from_stream(AgUiSseStream { rx });
    let mut resp = Response::new(body_stream);
    *resp.status_mut() = StatusCode::OK;
    let resp_headers = resp.headers_mut();
    resp_headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(CONTENT_TYPE_EVENT_STREAM),
    );
    resp_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    resp_headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
    if let Ok(v) = HeaderValue::from_str(&request_id) {
        resp_headers.insert("x-request-id", v);
    }
    metrics.observe_request(RouteLabel::Module, 200, started.elapsed());
    resp
}

// ── Observability Endpoints (/healthz, /readyz, /metrics) ────────────

pub async fn handle_healthz_http(gateway: Arc<GapHttpGateway>) -> Response<Body> {
    let started = Instant::now();
    let bytes = serde_json::to_vec(&json!({ "status": "ok" }))
        .unwrap_or_else(|_| br#"{"status":"ok"}"#.to_vec());
    let mut resp = Response::new(Body::from(bytes));
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(CONTENT_TYPE_APPLICATION_JSON),
    );
    gateway
        .metrics
        .observe_request(RouteLabel::Healthz, 200, started.elapsed());
    resp
}

pub async fn handle_readyz_http(gateway: Arc<GapHttpGateway>) -> Response<Body> {
    let started = Instant::now();
    let pinned = gateway.engine.pin_snapshot();
    let mut failing: Vec<&'static str> = Vec::new();
    if pinned.generation == 0 || pinned.branches.is_empty() {
        failing.push("snapshot_not_loaded");
    }
    if gateway.draining.load(Ordering::Acquire) {
        failing.push("draining");
    }
    let (status, payload) = if failing.is_empty() {
        let transport_snap = gateway.engine.transport_modes_status();
        let embed_model_id = pinned.index.embedding_model_id();
        (
            StatusCode::OK,
            json!({
                "status": "ready",
                "generation": pinned.generation,
                "branches": pinned.branches.len(),
                "federationInbound": gateway.peer.is_inbound_enabled(),
                "gapVersion": "2.2.0",
                "a2aRuntimeProfile": "lite",
                "snapshotCache": {
                    "fromCache": gateway.engine.snapshot_cache_from_cache(),
                },
                "responseCacheEnabled": gateway.engine.response_cache().is_enabled(),
                "preParseResponseCache": true,
                "embedIpc": true,
                "gapbIpc": true,
                "auditSequencer": "non_blocking_mpsc",
                "adaptiveEngine": true,
                "cedarEquivalenceBitset": true,
                "a2aPqcSigned": true,
                "hybridEmbeddings": {
                    "enabled": embed_model_id.is_some(),
                    "modelId": embed_model_id,
                },
                "localIpc": {
                    "enabled": transport_snap.as_ref().is_some_and(|s| s.local_ipc.enabled),
                },
                "ngcPeerUds": {
                    "enabled": gateway.engine.ngc_peer_uds_status().0,
                },
                "offlineLanPqc": {
                    "enabled": transport_snap.as_ref().is_some_and(|s| s.offline_lan.enabled),
                    "pairedPeers": transport_snap.as_ref().map_or(0, |s| s.paired_peers),
                },
            }),
        )
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            json!({
                "status": "not_ready",
                "failing": failing,
            }),
        )
    };
    let bytes = serde_json::to_vec(&payload).unwrap_or_else(|_| b"{}".to_vec());
    let mut resp = Response::new(Body::from(bytes));
    *resp.status_mut() = status;
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(CONTENT_TYPE_APPLICATION_JSON),
    );
    gateway
        .metrics
        .observe_request(RouteLabel::Readyz, status.as_u16(), started.elapsed());
    resp
}

pub async fn handle_metrics_http(gateway: Arc<GapHttpGateway>) -> Response<Body> {
    let started = Instant::now();
    let generation = gateway.engine.pin_snapshot().generation;
    let text = gateway.metrics.render_prometheus(generation);
    let mut resp = Response::new(Body::from(text));
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(CONTENT_TYPE_PROMETHEUS),
    );
    gateway
        .metrics
        .observe_request(RouteLabel::Metrics, 200, started.elapsed());
    resp
}

fn header_truthy(headers: &HeaderMap, name: &str) -> bool {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .is_some_and(|s| s.eq_ignore_ascii_case("true") || s == "1")
}
