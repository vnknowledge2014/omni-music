//! Durable A2A v1.0 (`CMP-021` + `CMP-024` Dual-Mode) backend backed by `SqliteTaskStore` (`tasks.db`).
//!
//! Replaces the volatile `InMemoryA2aBackend` wrapper with persistent per-tenant SQLite storage
//! tagged with `{ "kind": "a2a_task", "task": <A2aTask> }` so A2A tasks survive restarts and
//! cleanly coexist with GAP `TaskStatePayload` / `PendingApproval` rows in `tasks.db`.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use gap_a2a::inbound::{A2aTaskBackend, InboundSendRequest};
use gap_a2a::wire::{
    A2aArtifact, A2aMessage, A2aPart, A2aRole, A2aStreamEvent, A2aTask, A2aTaskState,
    A2aTaskStatus, TraceExtension,
};
use gap_core::artifact::MediaStage;
use gap_core::clock::{Clock, Timestamp};
use gap_core::context::RequestContext;
use gap_core::error::{ErrorCode, GapError, GapResult, MAX_ERROR_MESSAGE_CHARS};
use gap_core::ids::{TaskId, TenantScope};
use gap_core::traits::{BoxFuture, GraphqlEngine, GraphqlRequest};
use gap_sec::crypto::blake3_hash;
use gap_sec::json::JsonValue as GapJsonValue;
use gap_store::error::StoreError;
use gap_store::tasks::{
    SqliteTaskStore, TaskEventRecord, TaskQueryFilter, TaskRecord, TaskStatus, TaskStore,
    TaskTransitionRequest,
};
use serde_json::{json, Map as JsonMap, Value as JsonValue};

use crate::connectors::OmniRuntimeHandles;
use crate::gap_gateway::caller_ctx::caller_ctx_from_request;
use crate::gap_gateway::engine::OmniGapEngine;

/// Marker discriminator stored alongside serialized `A2aTask` envelopes in `tasks.db`.
const A2A_TASK_PAYLOAD_KIND: &str = "a2a_task";

/// Metadata key set on tasks executed via `OmniA2aTaskBackend::handle_text_message` (`CMP-029`).
const OMNI_AGENT_TASK_META_KEY: &str = "omniAgentTask";

fn a2a_state_to_progress(state: A2aTaskState) -> (MediaStage, f32) {
    match state {
        A2aTaskState::Submitted => (MediaStage::Queued, 0.0),
        A2aTaskState::Working => (MediaStage::Rendering, 50.0),
        A2aTaskState::InputRequired | A2aTaskState::AuthRequired => (MediaStage::Verifying, 50.0),
        A2aTaskState::Completed => (MediaStage::Completed, 100.0),
        A2aTaskState::Failed | A2aTaskState::Rejected => (MediaStage::Failed, 100.0),
        A2aTaskState::Canceled => (MediaStage::Cancelled, 100.0),
    }
}

#[derive(Clone)]
pub struct OmniA2aTextAgent {
    engine: std::sync::Weak<crate::gap_gateway::engine::OmniGapEngineInner>,
    clock: Arc<dyn Clock>,
}

impl fmt::Debug for OmniA2aTextAgent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OmniA2aTextAgent").finish_non_exhaustive()
    }
}

impl OmniA2aTextAgent {
    #[must_use]
    pub(crate) fn new(
        engine: std::sync::Weak<crate::gap_gateway::engine::OmniGapEngineInner>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self { engine, clock }
    }

    fn resolve_backend(&self) -> GapResult<OmniA2aTaskBackend> {
        let Some(inner) = self.engine.upgrade() else {
            return Err(GapError::new(
                ErrorCode::Internal,
                "OmniGapEngine dropped before A2A text agent execution",
            ));
        };
        let engine = Arc::new(OmniGapEngine::from_inner(inner));
        let Some(handles) = engine.runtime_handles() else {
            return Err(GapError::new(
                ErrorCode::Internal,
                "OmniRuntimeHandles unavailable for A2A text agent execution",
            ));
        };
        Ok(OmniA2aTaskBackend::new(
            engine,
            handles,
            Arc::clone(&self.clock),
        ))
    }
}

impl gap_server::A2aTextAgentHandler for OmniA2aTextAgent {
    fn handle_text_message<'a>(
        &'a self,
        ctx: &'a RequestContext,
        intent: &'a str,
        req: &'a InboundSendRequest,
    ) -> BoxFuture<'a, GapResult<Option<A2aTask>>> {
        Box::pin(async move {
            let backend = self.resolve_backend()?;
            backend.handle_cmp029_text_message(ctx, intent, req).await
        })
    }
}

/// Persistent A2A v1.0 task backend backed by `engine.stores().tasks` (`tasks.db`) and
/// `crate::agent::agent_chat_with_gap` for Dual-Mode natural-language prompts.
#[derive(Clone)]
pub struct OmniA2aTaskBackend {
    engine: Arc<OmniGapEngine>,
    handles: Arc<OmniRuntimeHandles>,
    clock: Arc<dyn Clock>,
}

impl fmt::Debug for OmniA2aTaskBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OmniA2aTaskBackend").finish_non_exhaustive()
    }
}

impl OmniA2aTaskBackend {
    /// Creates a new persistent A2A backend bound to `engine`, `handles`, and `clock`.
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

    fn task_store(&self) -> &Arc<SqliteTaskStore> {
        &self.engine.stores().tasks
    }

    fn redact_and_bound_error(&self, msg: &str) -> String {
        let first = self.engine.redactor().redact_error_message(msg);
        let scrubbed = crate::secrets::redact_secret_text(&first);
        if scrubbed.chars().count() <= MAX_ERROR_MESSAGE_CHARS {
            scrubbed
        } else {
            let mut out: String = scrubbed
                .chars()
                .take(MAX_ERROR_MESSAGE_CHARS.saturating_sub(3))
                .collect();
            out.push_str("...");
            out
        }
    }

    /// Shared `CMP-029` text-message handler invoked by both [`A2aTaskBackend::handle_text_message`]
    /// (`/a2a`) and [`OmniA2aTextAgent`] (`EmbeddedGateway`).
    pub(crate) async fn handle_cmp029_text_message(
        &self,
        ctx: &RequestContext,
        intent: &str,
        req: &InboundSendRequest,
    ) -> GapResult<Option<A2aTask>> {
        let text = intent.to_owned();
        let resolve_mode = req
            .message
            .metadata
            .get("gapMode")
            .and_then(|v| match v {
                GapJsonValue::String(s) => Some(s.as_str()),
                _ => None,
            })
            .is_some_and(|mode| mode.eq_ignore_ascii_case("resolve"));
        if resolve_mode {
            return Ok(None);
        }

        let task_id_val = TaskId::new_v7();
        let task_id = task_id_val.to_string();
        let context_id = req
            .message
            .context_id
            .clone()
            .unwrap_or_else(|| format!("omni-a2a-ctx-{task_id}"));

        let mut metadata = BTreeMap::new();
        req.trace.insert_into(&mut metadata);
        metadata.insert(
            OMNI_AGENT_TASK_META_KEY.to_owned(),
            GapJsonValue::Bool(true),
        );

        let bg_text = text.clone();
        let clarification_auto = extract_a2a_clarification_auto(&req.message);
        let requested_device_id = extract_a2a_target_device_id(&req.message);
        if req.return_immediately {
            let status = A2aTaskStatus {
                state: A2aTaskState::Submitted,
                message: None,
                timestamp: Some(self.clock.now_timestamp()),
            };
            let submitted_task = A2aTask {
                id: task_id.clone(),
                context_id: context_id.clone(),
                status,
                artifacts: Vec::new(),
                history: vec![req.message.clone()],
                metadata: metadata.clone(),
            };
            let tenant = ctx.tenant_scope();
            self.persist_new_task(&tenant, &submitted_task)?;

            let bg_self = self.clone();
            let bg_ctx = ctx.clone();
            let bg_history = submitted_task.history.clone();
            let bg_target_dev = requested_device_id.clone();
            tokio::spawn(async move {
                let store_id = task_id_val;
                let bg_tenant = bg_ctx.tenant_scope();
                let working_now = bg_self.clock.now_timestamp();
                let working_req = TaskTransitionRequest {
                    task_id: store_id,
                    to_status: TaskStatus::Working,
                    payload_json: None,
                    lease_owner: Some(Some("omni-a2a-agent".to_owned())),
                    lease_expires_at: None,
                    event_payload_json: json!({
                        "kind": "a2a_transition",
                        "state": A2aTaskState::Working.as_wire_str(),
                    })
                    .to_string(),
                    now: working_now,
                };
                if bg_self
                    .task_store()
                    .transition_task(&bg_tenant, &working_req)
                    .is_err()
                {
                    return;
                }

                let (status, artifacts) = bg_self
                    .execute_text_status(
                        &bg_ctx,
                        &task_id,
                        &context_id,
                        bg_text,
                        clarification_auto,
                        bg_target_dev,
                    )
                    .await;
                let completed_now = status
                    .timestamp
                    .unwrap_or_else(|| bg_self.clock.now_timestamp());
                let updated_task = A2aTask {
                    id: task_id,
                    context_id,
                    status,
                    artifacts,
                    history: bg_history,
                    metadata,
                };
                let _ = bg_self.transition_stored_task(
                    &bg_tenant,
                    store_id,
                    TaskStatus::Working,
                    &updated_task,
                    completed_now,
                );
            });

            return Ok(Some(submitted_task));
        }

        let (status, artifacts) = self
            .execute_text_status(
                ctx,
                &task_id,
                &context_id,
                text,
                clarification_auto,
                requested_device_id,
            )
            .await;
        let task = A2aTask {
            id: task_id,
            context_id,
            status,
            artifacts,
            history: vec![req.message.clone()],
            metadata,
        };
        self.persist_new_task(&ctx.tenant_scope(), &task)?;
        Ok(Some(task))
    }

    fn persist_new_task(&self, tenant: &TenantScope, task: &A2aTask) -> GapResult<()> {
        let store_id = parse_or_derive_task_id(&task.id)?;
        let status = a2a_state_to_task_status(task.status.state);
        let payload_json = encode_a2a_task_payload(task);
        let now = task
            .status
            .timestamp
            .unwrap_or_else(|| self.clock.now_timestamp());
        let event_payload_json = json!({
            "kind": A2A_TASK_PAYLOAD_KIND,
            "state": task.status.state.as_wire_str(),
        })
        .to_string();

        let record = TaskRecord {
            task_id: store_id,
            status,
            payload_json,
            lease_owner: None,
            lease_expires_at: None,
            updated_at: now,
        };
        let event = TaskEventRecord {
            task_id: store_id,
            seq: 1,
            status,
            payload_json: event_payload_json,
            emitted_at: now,
        };
        self.task_store()
            .put_task(tenant, &record, &event)
            .map_err(|e| store_err_to_gap(e, "a2a_put_task"))
    }

    fn transition_stored_task(
        &self,
        tenant: &TenantScope,
        store_id: TaskId,
        current_status: TaskStatus,
        task: &A2aTask,
        now: Timestamp,
    ) -> GapResult<()> {
        let target_status = a2a_state_to_task_status(task.status.state);
        if current_status != TaskStatus::Working && !current_status.is_terminal() {
            // SqliteTaskStore enforces `spec/06-runtime.md` FSM rules: e.g. `InputRequired`
            // and `Submitted` must enter `Working` before reaching `Completed` or `InputRequired`.
            let needs_working_hop = target_status != TaskStatus::Canceled
                && (current_status == TaskStatus::Submitted
                    || current_status == TaskStatus::InputRequired
                    || current_status == TaskStatus::AuthRequired);
            if needs_working_hop {
                let hop_req = TaskTransitionRequest {
                    task_id: store_id,
                    to_status: TaskStatus::Working,
                    payload_json: None,
                    lease_owner: None,
                    lease_expires_at: None,
                    event_payload_json: json!({
                        "kind": "a2a_transition",
                        "state": A2aTaskState::Working.as_wire_str(),
                    })
                    .to_string(),
                    now,
                };
                let _ = self
                    .task_store()
                    .transition_task(tenant, &hop_req)
                    .map_err(|e| store_err_to_gap(e, "a2a_transition_working"))?;
            }
        }

        let payload_json = encode_a2a_task_payload(task);
        let final_req = TaskTransitionRequest {
            task_id: store_id,
            to_status: target_status,
            payload_json: Some(payload_json),
            lease_owner: Some(None),
            lease_expires_at: Some(None),
            event_payload_json: json!({
                "kind": A2A_TASK_PAYLOAD_KIND,
                "state": task.status.state.as_wire_str(),
            })
            .to_string(),
            now,
        };
        let _ = self
            .task_store()
            .transition_task(tenant, &final_req)
            .map_err(|e| store_err_to_gap(e, "a2a_transition_final"))?;
        Ok(())
    }

    async fn execute_gapql_status(
        &self,
        ctx: &RequestContext,
        task_id: &str,
        context_id: &str,
        gapql: String,
        variables: Option<GapJsonValue>,
        trace: &TraceExtension,
    ) -> (A2aTaskStatus, Vec<A2aArtifact>) {
        let vars_map = match variables.as_ref().map(gap_json_to_serde) {
            Some(JsonValue::Object(m)) => m,
            _ => JsonMap::new(),
        };

        let gql_req = GraphqlRequest {
            query: Some(gapql),
            operation_name: None,
            variables: vars_map,
            extensions: JsonMap::new(),
        };
        let mut exec_ctx = ctx.clone();
        exec_ctx.hop = trace.hop;
        exec_ctx.trace.path = trace.path.clone();
        let mut caller = caller_ctx_from_request(&exec_ctx);
        caller.is_desktop_ipc = false;
        let gql_resp = crate::gap_gateway::caller_ctx::scope_caller_ctx(
            caller,
            self.engine.execute(&exec_ctx, gql_req),
        )
        .await;

        let is_approval = gql_resp
            .errors
            .iter()
            .any(|e| e.code() == ErrorCode::ApprovalRequired);
        let has_errors = !gql_resp.errors.is_empty();
        let state = if is_approval {
            A2aTaskState::InputRequired
        } else if has_errors && gql_resp.data.is_none() {
            A2aTaskState::Failed
        } else {
            A2aTaskState::Completed
        };

        let resp_val = serde_json::to_value(&gql_resp).unwrap_or_else(|_| json!({}));
        let gap_data = serde_to_gap_json(&resp_val);
        let out_part = A2aPart::Data {
            data: gap_data,
            media_type: "application/json".to_owned(),
            metadata: BTreeMap::new(),
        };

        let status = A2aTaskStatus {
            state,
            message: Some(A2aMessage {
                message_id: format!("msg-{}", ctx.request_id),
                context_id: Some(context_id.to_owned()),
                task_id: Some(task_id.to_owned()),
                role: A2aRole::Agent,
                parts: vec![out_part.clone()],
                metadata: BTreeMap::new(),
                extensions: Vec::new(),
                reference_task_ids: Vec::new(),
            }),
            timestamp: Some(self.clock.now_timestamp()),
        };

        let artifacts = if state == A2aTaskState::Completed {
            vec![A2aArtifact {
                artifact_id: format!("art-{task_id}-1"),
                name: Some("gapql-result".to_owned()),
                description: None,
                parts: vec![out_part],
                metadata: BTreeMap::new(),
                extensions: Vec::new(),
            }]
        } else {
            Vec::new()
        };

        (status, artifacts)
    }

    async fn execute_text_status(
        &self,
        ctx: &RequestContext,
        task_id: &str,
        context_id: &str,
        prompt: String,
        clarification_auto: bool,
        requested_device_id: Option<String>,
    ) -> (A2aTaskStatus, Vec<A2aArtifact>) {
        // Security invariant: remote A2A text prompts MUST NEVER gain desktop IPC privileges.
        let mut caller = caller_ctx_from_request(ctx);
        caller.is_desktop_ipc = false;

        let caller_perm = caller.permission.clone();
        let device_id = resolve_a2a_text_device_id(&caller, requested_device_id);
        let fallback_dev = if caller_perm == "write" {
            "desktop"
        } else {
            "a2a-remote"
        };
        let caller_dev = device_id.as_deref().unwrap_or(fallback_dev).to_owned();

        let raw_session_id = format!("a2a-{context_id}");
        let norm_session_id =
            crate::agent::normalize_a2a_session_id(&raw_session_id, &caller_perm, &caller_dev);

        let input = crate::agent::AgentChatInput {
            session_id: raw_session_id,
            prompt,
            context_json: None,
            agent_model: String::new(),
            api_base_url: String::new(),
            api_key: String::new(),
            device_id,
            target_device_id: None,
            caller,
            clarification_auto,
        };

        let result = crate::agent::agent_chat_with_gap(
            Arc::clone(&self.handles),
            Arc::clone(&self.engine),
            input,
            None,
        )
        .await;

        let pending_approvals = crate::agent::pending_gap_approvals_for_session(&norm_session_id);
        let pending_clarification = crate::agent::take_pending_gap_clarification(&norm_session_id);
        let now = self.clock.now_timestamp();

        match result {
            Ok(reply) => {
                let scrubbed_reply = self.redact_and_bound_error_free_text(&reply);
                let reply_requests_approval =
                    !pending_approvals.is_empty() || text_triggers_approval(&scrubbed_reply);

                if reply_requests_approval {
                    let mut parts = vec![A2aPart::Text {
                        text: scrubbed_reply,
                        metadata: BTreeMap::new(),
                    }];
                    if !pending_approvals.is_empty() {
                        let approvals_json: Vec<JsonValue> = pending_approvals
                            .iter()
                            .map(|a| {
                                json!({
                                    "taskId": a.task_id,
                                    "approvalId": a.approval_id,
                                    "operation": a.operation,
                                    "idempotencyKey": a.idempotency_key,
                                })
                            })
                            .collect();
                        parts.push(A2aPart::Data {
                            data: serde_to_gap_json(&json!({
                                "pendingApprovals": approvals_json,
                            })),
                            media_type: "application/json".to_owned(),
                            metadata: BTreeMap::new(),
                        });
                    }
                    let status = A2aTaskStatus {
                        state: A2aTaskState::InputRequired,
                        message: Some(A2aMessage {
                            message_id: format!("msg-approval-{task_id}"),
                            context_id: Some(context_id.to_owned()),
                            task_id: Some(task_id.to_owned()),
                            role: A2aRole::Agent,
                            parts,
                            metadata: BTreeMap::new(),
                            extensions: Vec::new(),
                            reference_task_ids: Vec::new(),
                        }),
                        timestamp: Some(now),
                    };
                    (status, Vec::new())
                } else if let Some(clar) = pending_clarification {
                    let recommended_opt = clar
                        .options
                        .iter()
                        .find(|o| o.recommended)
                        .or_else(|| clar.options.first())
                        .cloned();
                    let clar_data = json!({
                        "kind": "clarification_required",
                        "question": clar.question,
                        "reason": clar.reason,
                        "missingSlots": clar.missing_slots,
                        "round": clar.round,
                        "maxRounds": clar.max_rounds,
                        "allowFreeText": clar.allow_free_text,
                        "options": clar.options,
                        "recommendedOption": recommended_opt,
                    });
                    let parts = vec![
                        A2aPart::Text {
                            text: scrubbed_reply,
                            metadata: BTreeMap::new(),
                        },
                        A2aPart::Data {
                            data: serde_to_gap_json(&clar_data),
                            media_type: "application/json".to_owned(),
                            metadata: BTreeMap::new(),
                        },
                    ];
                    let status = A2aTaskStatus {
                        state: A2aTaskState::InputRequired,
                        message: Some(A2aMessage {
                            message_id: format!("msg-clarify-{task_id}"),
                            context_id: Some(context_id.to_owned()),
                            task_id: Some(task_id.to_owned()),
                            role: A2aRole::Agent,
                            parts,
                            metadata: BTreeMap::new(),
                            extensions: Vec::new(),
                            reference_task_ids: Vec::new(),
                        }),
                        timestamp: Some(now),
                    };
                    (status, Vec::new())
                } else {
                    let out_part = A2aPart::Text {
                        text: scrubbed_reply,
                        metadata: BTreeMap::new(),
                    };
                    let status = A2aTaskStatus {
                        state: A2aTaskState::Completed,
                        message: Some(A2aMessage {
                            message_id: format!("msg-reply-{task_id}"),
                            context_id: Some(context_id.to_owned()),
                            task_id: Some(task_id.to_owned()),
                            role: A2aRole::Agent,
                            parts: vec![out_part.clone()],
                            metadata: BTreeMap::new(),
                            extensions: Vec::new(),
                            reference_task_ids: Vec::new(),
                        }),
                        timestamp: Some(now),
                    };
                    let artifacts = vec![A2aArtifact {
                        artifact_id: format!("art-{task_id}-1"),
                        name: Some("agent-response".to_owned()),
                        description: Some("Omni Music AI Librarian response".to_owned()),
                        parts: vec![out_part],
                        metadata: BTreeMap::new(),
                        extensions: Vec::new(),
                    }];
                    (status, artifacts)
                }
            }
            Err(err) => {
                let scrubbed_err = self.redact_and_bound_error(&err);
                let is_approval = !pending_approvals.is_empty()
                    || err.contains("ApprovalRequired")
                    || err.to_ascii_lowercase().contains("approval");
                let state = if is_approval {
                    A2aTaskState::InputRequired
                } else {
                    A2aTaskState::Failed
                };
                let status = A2aTaskStatus {
                    state,
                    message: Some(A2aMessage {
                        message_id: format!("msg-err-{task_id}"),
                        context_id: Some(context_id.to_owned()),
                        task_id: Some(task_id.to_owned()),
                        role: A2aRole::Agent,
                        parts: vec![A2aPart::Text {
                            text: scrubbed_err,
                            metadata: BTreeMap::new(),
                        }],
                        metadata: BTreeMap::new(),
                        extensions: Vec::new(),
                        reference_task_ids: Vec::new(),
                    }),
                    timestamp: Some(now),
                };
                (status, Vec::new())
            }
        }
    }

    fn evaluate_pending_approvals_status(
        &self,
        tenant: &TenantScope,
        task_id: &str,
        context_id: &str,
        reply_msg_id: &str,
        pending: &[JsonValue],
    ) -> (A2aTaskStatus, Vec<A2aArtifact>) {
        let mut statuses = Vec::with_capacity(pending.len());
        let mut any_rejected = false;
        let mut any_canceled = false;
        let mut all_completed = !pending.is_empty();

        for item in pending {
            let tid_raw = item
                .get("taskId")
                .or_else(|| item.get("task_id"))
                .and_then(JsonValue::as_str)
                .unwrap_or_default();
            let approval_id = item
                .get("approvalId")
                .or_else(|| item.get("approval_id"))
                .and_then(JsonValue::as_str)
                .unwrap_or_default();
            let operation = item
                .get("operation")
                .and_then(JsonValue::as_str)
                .unwrap_or_default();

            let status_label = match parse_or_derive_task_id(tid_raw)
                .ok()
                .and_then(|parsed| self.task_store().get_task(tenant, parsed).ok().flatten())
            {
                Some(rec) => match rec.status {
                    TaskStatus::Completed => "completed",
                    TaskStatus::Rejected => {
                        any_rejected = true;
                        all_completed = false;
                        "rejected"
                    }
                    TaskStatus::Canceled => {
                        any_canceled = true;
                        all_completed = false;
                        "canceled"
                    }
                    TaskStatus::Failed => {
                        all_completed = false;
                        "failed"
                    }
                    TaskStatus::InputRequired => {
                        all_completed = false;
                        "input_required"
                    }
                    TaskStatus::Working => {
                        all_completed = false;
                        "working"
                    }
                    TaskStatus::Submitted => {
                        all_completed = false;
                        "submitted"
                    }
                    TaskStatus::AuthRequired => {
                        all_completed = false;
                        "auth_required"
                    }
                },
                None => {
                    all_completed = false;
                    "not_found"
                }
            };
            statuses.push(json!({
                "taskId": tid_raw,
                "approvalId": approval_id,
                "operation": operation,
                "status": status_label,
            }));
        }

        let (state, summary) = if any_rejected {
            (
                A2aTaskState::Rejected,
                "One or more pending approvals were rejected.",
            )
        } else if any_canceled {
            (
                A2aTaskState::Canceled,
                "One or more pending approvals were canceled.",
            )
        } else if all_completed {
            (
                A2aTaskState::Completed,
                "All pending approvals have been completed.",
            )
        } else {
            (
                A2aTaskState::InputRequired,
                "One or more approvals are still awaiting confirmation.",
            )
        };

        let text_part = A2aPart::Text {
            text: summary.to_owned(),
            metadata: BTreeMap::new(),
        };
        let data_part = A2aPart::Data {
            data: serde_to_gap_json(&json!({
                "pendingApprovals": statuses,
            })),
            media_type: "application/json".to_owned(),
            metadata: BTreeMap::new(),
        };
        let status = A2aTaskStatus {
            state,
            message: Some(A2aMessage {
                message_id: format!("msg-approvals-{reply_msg_id}"),
                context_id: Some(context_id.to_owned()),
                task_id: Some(task_id.to_owned()),
                role: A2aRole::Agent,
                parts: vec![text_part.clone(), data_part.clone()],
                metadata: BTreeMap::new(),
                extensions: Vec::new(),
                reference_task_ids: Vec::new(),
            }),
            timestamp: Some(self.clock.now_timestamp()),
        };
        let artifacts = if state == A2aTaskState::Completed {
            vec![A2aArtifact {
                artifact_id: format!("art-{task_id}-approvals"),
                name: Some("approval-status".to_owned()),
                description: None,
                parts: vec![text_part, data_part],
                metadata: BTreeMap::new(),
                extensions: Vec::new(),
            }]
        } else {
            Vec::new()
        };
        (status, artifacts)
    }

    fn redact_and_bound_error_free_text(&self, text: &str) -> String {
        let first = self.engine.redactor().redact_error_message(text);
        crate::secrets::redact_secret_text(&first)
    }
}

impl A2aTaskBackend for OmniA2aTaskBackend {
    fn submit_gapql<'a>(
        &'a self,
        ctx: &'a RequestContext,
        gapql: String,
        variables: Option<GapJsonValue>,
        req: &'a InboundSendRequest,
    ) -> BoxFuture<'a, GapResult<A2aTask>> {
        Box::pin(async move {
            let task_id_val = TaskId::new_v7();
            let task_id = task_id_val.to_string();
            let context_id = req
                .message
                .context_id
                .clone()
                .unwrap_or_else(|| format!("omni-a2a-ctx-{task_id}"));

            let mut metadata = BTreeMap::new();
            req.trace.insert_into(&mut metadata);

            if req.return_immediately {
                let status = A2aTaskStatus {
                    state: A2aTaskState::Submitted,
                    message: None,
                    timestamp: Some(self.clock.now_timestamp()),
                };
                let submitted_task = A2aTask {
                    id: task_id.clone(),
                    context_id: context_id.clone(),
                    status,
                    artifacts: Vec::new(),
                    history: vec![req.message.clone()],
                    metadata: metadata.clone(),
                };
                let tenant = ctx.tenant_scope();
                self.persist_new_task(&tenant, &submitted_task)?;

                let bg_self = self.clone();
                let bg_ctx = ctx.clone();
                let bg_trace = req.trace.clone();
                let bg_history = submitted_task.history.clone();
                tokio::spawn(async move {
                    let store_id = task_id_val;
                    let bg_tenant = bg_ctx.tenant_scope();
                    let working_now = bg_self.clock.now_timestamp();
                    let working_req = TaskTransitionRequest {
                        task_id: store_id,
                        to_status: TaskStatus::Working,
                        payload_json: None,
                        lease_owner: Some(Some("omni-a2a-worker".to_owned())),
                        lease_expires_at: None,
                        event_payload_json: json!({
                            "kind": "a2a_transition",
                            "state": A2aTaskState::Working.as_wire_str(),
                        })
                        .to_string(),
                        now: working_now,
                    };
                    if bg_self
                        .task_store()
                        .transition_task(&bg_tenant, &working_req)
                        .is_err()
                    {
                        return;
                    }

                    let (status, artifacts) = bg_self
                        .execute_gapql_status(
                            &bg_ctx,
                            &task_id,
                            &context_id,
                            gapql,
                            variables,
                            &bg_trace,
                        )
                        .await;
                    let completed_now = status
                        .timestamp
                        .unwrap_or_else(|| bg_self.clock.now_timestamp());
                    let updated_task = A2aTask {
                        id: task_id,
                        context_id,
                        status,
                        artifacts,
                        history: bg_history,
                        metadata,
                    };
                    let _ = bg_self.transition_stored_task(
                        &bg_tenant,
                        store_id,
                        TaskStatus::Working,
                        &updated_task,
                        completed_now,
                    );
                });

                return Ok(submitted_task);
            }

            let (status, artifacts) = self
                .execute_gapql_status(ctx, &task_id, &context_id, gapql, variables, &req.trace)
                .await;
            let task = A2aTask {
                id: task_id,
                context_id,
                status,
                artifacts,
                history: vec![req.message.clone()],
                metadata,
            };
            self.persist_new_task(&ctx.tenant_scope(), &task)?;
            Ok(task)
        })
    }

    fn handle_text_message<'a>(
        &'a self,
        ctx: &'a RequestContext,
        intent: &'a str,
        req: &'a InboundSendRequest,
    ) -> BoxFuture<'a, GapResult<Option<A2aTask>>> {
        Box::pin(self.handle_cmp029_text_message(ctx, intent, req))
    }

    fn resume_task<'a>(
        &'a self,
        ctx: &'a RequestContext,
        task_id: &'a str,
        req: &'a InboundSendRequest,
    ) -> BoxFuture<'a, GapResult<A2aTask>> {
        Box::pin(async move {
            let store_id = parse_or_derive_task_id(task_id)?;
            let tenant = ctx.tenant_scope();
            let record = self
                .task_store()
                .get_task(&tenant, store_id)
                .map_err(|e| store_err_to_gap(e, "a2a_resume_get"))?
                .ok_or_else(|| {
                    GapError::new(
                        ErrorCode::TaskNotFound,
                        format!("task `{task_id}` not found"),
                    )
                })?;

            let mut task = decode_a2a_task_payload(&record.payload_json)?.ok_or_else(|| {
                GapError::new(
                    ErrorCode::TaskNotFound,
                    format!("task `{task_id}` not found"),
                )
            })?;

            if task.status.state != A2aTaskState::InputRequired {
                return Err(GapError::new(
                    ErrorCode::ValidationError,
                    format!(
                        "task `{task_id}` is in state {} and cannot accept continuation input",
                        task.status.state.as_wire_str()
                    ),
                ));
            }
            if let Some(ref cid) = req.message.context_id {
                if *cid != task.context_id {
                    return Err(GapError::new(
                        ErrorCode::ValidationError,
                        "continuation message.contextId does not match task contextId",
                    ));
                }
            }

            task.history.push(req.message.clone());
            req.trace.insert_into(&mut task.metadata);

            let prev_pending_approvals = extract_pending_approvals_from_task(&task);
            let is_check_approvals = message_requests_check_approvals(&req.message);
            let has_nonempty_text = !collect_optional_text_from_message(&req.message).is_empty();
            let (next_status, next_artifacts) = if let Some((gapql, variables)) =
                extract_gapql_payload_from_message(&req.message)?
            {
                self.execute_gapql_status(
                    ctx,
                    &task.id,
                    &task.context_id,
                    gapql,
                    variables,
                    &req.trace,
                )
                .await
            } else if !prev_pending_approvals.is_empty()
                && (is_check_approvals || !has_nonempty_text)
            {
                self.evaluate_pending_approvals_status(
                    &tenant,
                    &task.id,
                    &task.context_id,
                    &req.message.message_id,
                    &prev_pending_approvals,
                )
            } else if task.metadata.get(OMNI_AGENT_TASK_META_KEY) == Some(&GapJsonValue::Bool(true))
            {
                let continuation_text = extract_a2a_continuation_text(&req.message, &task);
                let clarification_auto = extract_a2a_clarification_auto(&req.message);
                let requested_device_id = extract_a2a_target_device_id(&req.message);
                if continuation_text.is_empty() {
                    (
                        A2aTaskStatus {
                            state: A2aTaskState::Completed,
                            message: Some(A2aMessage {
                                message_id: format!("msg-resume-{}", req.message.message_id),
                                context_id: Some(task.context_id.clone()),
                                task_id: Some(task.id.clone()),
                                role: A2aRole::Agent,
                                parts: vec![A2aPart::Text {
                                    text: "input accepted; task completed".to_owned(),
                                    metadata: BTreeMap::new(),
                                }],
                                metadata: BTreeMap::new(),
                                extensions: Vec::new(),
                                reference_task_ids: Vec::new(),
                            }),
                            timestamp: Some(self.clock.now_timestamp()),
                        },
                        Vec::new(),
                    )
                } else {
                    self.execute_text_status(
                        ctx,
                        &task.id,
                        &task.context_id,
                        continuation_text,
                        clarification_auto,
                        requested_device_id,
                    )
                    .await
                }
            } else {
                (
                    A2aTaskStatus {
                        state: A2aTaskState::Completed,
                        message: Some(A2aMessage {
                            message_id: format!("msg-resume-{}", req.message.message_id),
                            context_id: Some(task.context_id.clone()),
                            task_id: Some(task.id.clone()),
                            role: A2aRole::Agent,
                            parts: vec![A2aPart::Text {
                                text: "input accepted; task completed".to_owned(),
                                metadata: BTreeMap::new(),
                            }],
                            metadata: BTreeMap::new(),
                            extensions: Vec::new(),
                            reference_task_ids: Vec::new(),
                        }),
                        timestamp: Some(self.clock.now_timestamp()),
                    },
                    Vec::new(),
                )
            };

            let now = next_status
                .timestamp
                .unwrap_or_else(|| self.clock.now_timestamp());
            task.status = next_status;
            if !next_artifacts.is_empty() {
                task.artifacts = next_artifacts;
            }

            self.transition_stored_task(&tenant, store_id, record.status, &task, now)?;
            Ok(task)
        })
    }

    fn get_task<'a>(
        &'a self,
        ctx: &'a RequestContext,
        task_id: &'a str,
    ) -> BoxFuture<'a, GapResult<Option<A2aTask>>> {
        Box::pin(async move {
            let store_id = match parse_or_derive_task_id(task_id) {
                Ok(id) => id,
                Err(_) => return Ok(None),
            };
            let tenant = ctx.tenant_scope();
            let Some(record) = self
                .task_store()
                .get_task(&tenant, store_id)
                .map_err(|e| store_err_to_gap(e, "a2a_get_task"))?
            else {
                return Ok(None);
            };
            decode_a2a_task_payload(&record.payload_json)
        })
    }

    fn list_tasks<'a>(
        &'a self,
        ctx: &'a RequestContext,
        context_id: Option<&'a str>,
        limit: usize,
    ) -> BoxFuture<'a, GapResult<Vec<A2aTask>>> {
        Box::pin(async move {
            let tenant = ctx.tenant_scope();
            let records = self
                .task_store()
                .list_tasks(&tenant, &TaskQueryFilter::default())
                .map_err(|e| store_err_to_gap(e, "a2a_list_tasks"))?;

            let mut out = Vec::new();
            for record in records {
                if let Some(task) = decode_a2a_task_payload(&record.payload_json)? {
                    if context_id.is_none_or(|cid| task.context_id == cid) {
                        out.push(task);
                        if out.len() >= limit {
                            break;
                        }
                    }
                }
            }
            Ok(out)
        })
    }

    fn cancel_task<'a>(
        &'a self,
        ctx: &'a RequestContext,
        task_id: &'a str,
    ) -> BoxFuture<'a, GapResult<A2aTask>> {
        Box::pin(async move {
            let store_id = parse_or_derive_task_id(task_id)?;
            let tenant = ctx.tenant_scope();
            let record = self
                .task_store()
                .get_task(&tenant, store_id)
                .map_err(|e| store_err_to_gap(e, "a2a_cancel_get"))?
                .ok_or_else(|| {
                    GapError::new(
                        ErrorCode::TaskNotFound,
                        format!("task `{task_id}` not found"),
                    )
                })?;

            let mut task = decode_a2a_task_payload(&record.payload_json)?.ok_or_else(|| {
                GapError::new(
                    ErrorCode::TaskNotFound,
                    format!("task `{task_id}` not found"),
                )
            })?;

            if !task.status.state.is_terminal() {
                let now = self.clock.now_timestamp();
                task.status = A2aTaskStatus {
                    state: A2aTaskState::Canceled,
                    message: None,
                    timestamp: Some(now),
                };
                self.transition_stored_task(&tenant, store_id, record.status, &task, now)?;
            }
            Ok(task)
        })
    }

    fn subscribe_task<'a>(
        &'a self,
        ctx: &'a RequestContext,
        task_id: &'a str,
    ) -> BoxFuture<'a, GapResult<Vec<A2aStreamEvent>>> {
        Box::pin(async move {
            let store_id = parse_or_derive_task_id(task_id)?;
            let tenant = ctx.tenant_scope();
            let record = self
                .task_store()
                .get_task(&tenant, store_id)
                .map_err(|e| store_err_to_gap(e, "a2a_subscribe_get"))?
                .ok_or_else(|| {
                    GapError::new(
                        ErrorCode::TaskNotFound,
                        format!("task `{task_id}` not found"),
                    )
                })?;

            let task = decode_a2a_task_payload(&record.payload_json)?.ok_or_else(|| {
                GapError::new(
                    ErrorCode::TaskNotFound,
                    format!("task `{task_id}` not found"),
                )
            })?;

            let mut events = vec![
                A2aStreamEvent::Task(task.clone()),
                A2aStreamEvent::StatusUpdate {
                    task_id: task.id.clone(),
                    context_id: task.context_id.clone(),
                    status: task.status.clone(),
                    metadata: BTreeMap::new(),
                },
            ];
            let (stage, percent) = a2a_state_to_progress(task.status.state);
            let progress_ev = A2aStreamEvent::ProgressUpdate {
                task_id: task.id.clone(),
                context_id: task.context_id.clone(),
                stage,
                percent,
                eta_secs: None,
                preview_artifact: None,
                checkpoint_token: None,
                metadata: BTreeMap::new(),
            };
            progress_ev.validate()?;
            events.push(progress_ev);
            for (idx, artifact) in task.artifacts.iter().enumerate() {
                events.push(A2aStreamEvent::ArtifactUpdate {
                    task_id: task.id.clone(),
                    context_id: task.context_id.clone(),
                    artifact: artifact.clone(),
                    append: false,
                    last_chunk: idx + 1 == task.artifacts.len(),
                    metadata: BTreeMap::new(),
                });
            }
            Ok(events)
        })
    }

    fn record_task<'a>(
        &'a self,
        ctx: &'a RequestContext,
        task: A2aTask,
    ) -> BoxFuture<'a, GapResult<()>> {
        Box::pin(async move {
            let tenant = ctx.tenant_scope();
            let store_id = parse_or_derive_task_id(&task.id)?;
            if let Some(existing) = self
                .task_store()
                .get_task(&tenant, store_id)
                .map_err(|e| store_err_to_gap(e, "a2a_record_get"))?
            {
                let target_status = a2a_state_to_task_status(task.status.state);
                if existing.status.is_terminal()
                    || existing.status == target_status
                    || (existing.status == TaskStatus::Working
                        && target_status == TaskStatus::Submitted)
                {
                    return Ok(());
                }
                let now = task
                    .status
                    .timestamp
                    .unwrap_or_else(|| self.clock.now_timestamp());
                return self.transition_stored_task(&tenant, store_id, existing.status, &task, now);
            }
            self.persist_new_task(&tenant, &task)
        })
    }
}

fn parse_or_derive_task_id(raw: &str) -> GapResult<TaskId> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(GapError::new(
            ErrorCode::ValidationError,
            "taskId must not be empty",
        ));
    }
    if let Ok(id) = TaskId::parse(trimmed) {
        return Ok(id);
    }
    // Deterministic RFC 9562 UUIDv7 mapping for synthetic A2A IDs (e.g. `a2a-resolve-*`)
    // anchored at 2020-01-01T00:00:00Z so they never collide with wall-clock `TaskId::new_v7()`.
    const SYNTHETIC_EPOCH_MS: u64 = 1_577_836_800_000;
    let mut material = Vec::with_capacity(15 + trimmed.len());
    material.extend_from_slice(b"omni-a2a-id-v1:");
    material.extend_from_slice(trimmed.as_bytes());
    let digest = blake3_hash(&material);
    let mut offset = [0u8; 8];
    offset[4..8].copy_from_slice(&digest[0..4]);
    let mut rand_bytes = [0u8; 10];
    rand_bytes.copy_from_slice(&digest[6..16]);
    Ok(TaskId::from_unix_ms(
        SYNTHETIC_EPOCH_MS.saturating_add(u64::from_be_bytes(offset)),
        rand_bytes,
    ))
}

const fn a2a_state_to_task_status(state: A2aTaskState) -> TaskStatus {
    match state {
        A2aTaskState::Submitted => TaskStatus::Submitted,
        A2aTaskState::Working => TaskStatus::Working,
        A2aTaskState::Completed => TaskStatus::Completed,
        A2aTaskState::Failed => TaskStatus::Failed,
        A2aTaskState::Canceled => TaskStatus::Canceled,
        A2aTaskState::InputRequired => TaskStatus::InputRequired,
        A2aTaskState::Rejected => TaskStatus::Rejected,
        A2aTaskState::AuthRequired => TaskStatus::AuthRequired,
    }
}

fn encode_a2a_task_payload(task: &A2aTask) -> String {
    let mut envelope = BTreeMap::new();
    envelope.insert(
        "kind".to_owned(),
        GapJsonValue::String(A2A_TASK_PAYLOAD_KIND.to_owned()),
    );
    envelope.insert("task".to_owned(), task.to_json_value());
    GapJsonValue::Object(envelope).to_jcs_string()
}

fn decode_a2a_task_payload(payload_json: &str) -> GapResult<Option<A2aTask>> {
    let Ok(val) = GapJsonValue::parse(payload_json) else {
        return Ok(None);
    };
    let Some(obj) = val.as_object() else {
        return Ok(None);
    };
    if obj.get("kind").and_then(GapJsonValue::as_str) != Some(A2A_TASK_PAYLOAD_KIND) {
        return Ok(None);
    }
    let Some(task_val) = obj.get("task") else {
        return Ok(None);
    };
    A2aTask::from_json_value(task_val).map(Some)
}

fn store_err_to_gap(err: StoreError, correlation_id: &str) -> GapError {
    match err {
        StoreError::NotFound => GapError::new(ErrorCode::TaskNotFound, "task not found"),
        StoreError::Conflict => GapError::new(
            ErrorCode::TaskInvalidState,
            "conflicting task state transition",
        ),
        other => other.into_gap_error(correlation_id),
    }
}

fn text_triggers_approval(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    text.contains("ApprovalRequired")
        || lower.contains("approval required")
        || lower.contains("awaiting human approval")
        || lower.contains("requires human approval")
        || lower.contains("pending approval")
}

fn extract_gapql_payload_from_message(
    msg: &A2aMessage,
) -> GapResult<Option<(String, Option<GapJsonValue>)>> {
    for part in &msg.parts {
        if let A2aPart::Data { data, .. } = part {
            if let Some(gapql_val) = data.get("gapql") {
                let gapql = gapql_val
                    .as_str()
                    .ok_or_else(|| {
                        GapError::new(
                            ErrorCode::ValidationError,
                            "data.gapql must be a GraphQL string",
                        )
                    })?
                    .to_owned();
                let variables = data.get("variables").cloned();
                return Ok(Some((gapql, variables)));
            }
        }
    }
    Ok(None)
}

fn extract_a2a_target_device_id(msg: &A2aMessage) -> Option<String> {
    const KEYS: [&str; 4] = ["targetDeviceId", "target_device_id", "deviceId", "device_id"];
    for key in KEYS {
        if let Some(GapJsonValue::String(s)) = msg.metadata.get(key) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    for part in &msg.parts {
        let A2aPart::Data { data, .. } = part else {
            continue;
        };
        let val = gap_json_to_serde(data);
        for key in KEYS {
            if let Some(s) = val
                .get(key)
                .and_then(JsonValue::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Some(s.to_owned());
            }
        }
    }
    None
}

fn extract_pending_approvals_from_task(task: &A2aTask) -> Vec<JsonValue> {
    let Some(ref msg) = task.status.message else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for part in &msg.parts {
        let A2aPart::Data { data, .. } = part else {
            continue;
        };
        let val = gap_json_to_serde(data);
        if let Some(arr) = val
            .get("pendingApprovals")
            .or_else(|| val.pointer("/extensions/gap/pendingApprovals"))
            .and_then(JsonValue::as_array)
        {
            out.extend(arr.iter().cloned());
        }
    }
    out
}

fn message_requests_check_approvals(msg: &A2aMessage) -> bool {
    msg.parts.iter().any(|part| match part {
        A2aPart::Data { data, .. } => {
            let val = gap_json_to_serde(data);
            val.get("action")
                .and_then(JsonValue::as_str)
                .is_some_and(|a| a.trim().eq_ignore_ascii_case("check_approvals"))
        }
        _ => false,
    })
}

fn collect_optional_text_from_message(msg: &A2aMessage) -> String {
    let mut segments = Vec::new();
    for part in &msg.parts {
        if let A2aPart::Text { text, .. } = part {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                segments.push(trimmed.to_owned());
            }
        }
    }
    segments.join(" ")
}

fn gap_json_has_auto_clarification_flag(v: &GapJsonValue) -> bool {
    let obj = gap_json_to_serde(v);
    let mode_auto = obj
        .get("clarificationMode")
        .or_else(|| obj.get("clarification_mode"))
        .and_then(JsonValue::as_str)
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("auto"));
    let non_interactive = obj
        .get("nonInteractive")
        .or_else(|| obj.get("non_interactive"))
        .and_then(JsonValue::as_bool)
        .unwrap_or(false);
    let clar_auto = obj
        .get("clarificationAuto")
        .or_else(|| obj.get("clarification_auto"))
        .and_then(JsonValue::as_bool)
        .unwrap_or(false);
    mode_auto || non_interactive || clar_auto
}

fn extract_a2a_clarification_auto(msg: &A2aMessage) -> bool {
    let meta_mode_auto = msg
        .metadata
        .get("clarificationMode")
        .or_else(|| msg.metadata.get("clarification_mode"))
        .and_then(|v| match v {
            GapJsonValue::String(s) => Some(s.as_str()),
            _ => None,
        })
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("auto"));
    let meta_non_interactive = msg
        .metadata
        .get("nonInteractive")
        .or_else(|| msg.metadata.get("non_interactive"))
        .or_else(|| msg.metadata.get("clarificationAuto"))
        .or_else(|| msg.metadata.get("clarification_auto"))
        .is_some_and(|v| matches!(v, GapJsonValue::Bool(true)));
    if meta_mode_auto || meta_non_interactive {
        return true;
    }
    msg.parts.iter().any(|p| match p {
        A2aPart::Data { data, .. } => gap_json_has_auto_clarification_flag(data),
        _ => false,
    })
}

fn extract_a2a_continuation_text(msg: &A2aMessage, prev_task: &A2aTask) -> String {
    let direct = collect_optional_text_from_message(msg);
    if !direct.is_empty() {
        return direct;
    }
    for part in &msg.parts {
        let A2aPart::Data { data, .. } = part else {
            continue;
        };
        let val = gap_json_to_serde(data);
        for key in [
            "replyText",
            "reply_text",
            "selectedOptionText",
            "selected_option_text",
            "answer",
            "text",
        ] {
            if let Some(s) = val.get(key).and_then(JsonValue::as_str).map(str::trim).filter(|s| !s.is_empty()) {
                return s.to_owned();
            }
        }
        if let Some(opt_id) = val
            .get("selectedOptionId")
            .or_else(|| val.get("selected_option_id"))
            .and_then(JsonValue::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Some(prev_msg) = &prev_task.status.message {
                for prev_part in &prev_msg.parts {
                    let A2aPart::Data { data: prev_data, .. } = prev_part else {
                        continue;
                    };
                    let prev_val = gap_json_to_serde(prev_data);
                    if let Some(opts) = prev_val.get("options").and_then(JsonValue::as_array) {
                        if let Some(found) = opts.iter().find(|o| {
                            o.get("id").and_then(JsonValue::as_str) == Some(opt_id)
                        }) {
                            if let Some(rt) = found
                                .get("reply_text")
                                .or_else(|| found.get("label"))
                                .and_then(JsonValue::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                            {
                                return rt.to_owned();
                            }
                        }
                    }
                }
            }
            return opt_id.to_owned();
        }
    }
    String::new()
}

fn serde_to_gap_json(v: &JsonValue) -> GapJsonValue {
    match v {
        JsonValue::Null => GapJsonValue::Null,
        JsonValue::Bool(b) => GapJsonValue::Bool(*b),
        JsonValue::Number(n) => {
            if let Some(i) = n.as_i64() {
                GapJsonValue::Int(i)
            } else if let Some(u) = n.as_u64() {
                i64::try_from(u)
                    .map(GapJsonValue::Int)
                    .unwrap_or_else(|_| GapJsonValue::Float(u as f64))
            } else if let Some(f) = n.as_f64() {
                GapJsonValue::Float(f)
            } else {
                GapJsonValue::Null
            }
        }
        JsonValue::String(s) => GapJsonValue::String(s.clone()),
        JsonValue::Array(arr) => GapJsonValue::Array(arr.iter().map(serde_to_gap_json).collect()),
        JsonValue::Object(map) => {
            let mut out = BTreeMap::new();
            for (k, val) in map {
                out.insert(k.clone(), serde_to_gap_json(val));
            }
            GapJsonValue::Object(out)
        }
    }
}

fn resolve_a2a_text_device_id(
    caller: &crate::gap_gateway::caller_ctx::OmniCallerCtx,
    requested_device_id: Option<String>,
) -> Option<String> {
    if caller.permission == "write" {
        requested_device_id
            .filter(|d| !d.trim().is_empty())
            .or_else(|| {
                caller
                    .paired_device_id
                    .clone()
                    .filter(|d| !d.trim().is_empty())
            })
            .or_else(|| Some("desktop".to_owned()))
    } else {
        caller
            .paired_device_id
            .clone()
            .filter(|d| !d.trim().is_empty() && !d.eq_ignore_ascii_case("desktop"))
            .or_else(|| Some("a2a-remote".to_owned()))
    }
}

fn gap_json_to_serde(v: &GapJsonValue) -> JsonValue {
    match v {
        GapJsonValue::Null => JsonValue::Null,
        GapJsonValue::Bool(b) => JsonValue::Bool(*b),
        GapJsonValue::Int(i) => JsonValue::Number((*i).into()),
        GapJsonValue::Float(f) => serde_json::Number::from_f64(*f)
            .map(JsonValue::Number)
            .unwrap_or(JsonValue::Null),
        GapJsonValue::String(s) => JsonValue::String(s.clone()),
        GapJsonValue::Array(arr) => JsonValue::Array(arr.iter().map(gap_json_to_serde).collect()),
        GapJsonValue::Object(map) => {
            let mut out = JsonMap::with_capacity(map.len());
            for (k, val) in map {
                out.insert(k.clone(), gap_json_to_serde(val));
            }
            JsonValue::Object(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gap_gateway::caller_ctx::OmniCallerCtx;

    #[test]
    fn a2a_text_device_targeting_respects_permission_boundaries() {
        let ip = "127.0.0.1".parse().unwrap();

        let writer = OmniCallerCtx::admin_web(ip);
        assert_eq!(
            resolve_a2a_text_device_id(&writer, None).as_deref(),
            Some("desktop")
        );
        assert_eq!(
            resolve_a2a_text_device_id(&writer, Some("phone-1".to_owned())).as_deref(),
            Some("phone-1")
        );

        let playback = OmniCallerCtx::paired("kiosk-2", "playback", ip);
        assert_eq!(
            resolve_a2a_text_device_id(&playback, Some("desktop".to_owned())).as_deref(),
            Some("kiosk-2")
        );

        let reader = OmniCallerCtx::paired("desktop", "read", ip);
        assert_eq!(
            resolve_a2a_text_device_id(&reader, Some("desktop".to_owned())).as_deref(),
            Some("a2a-remote")
        );

        let guest = OmniCallerCtx::guest(ip);
        assert_eq!(
            resolve_a2a_text_device_id(&guest, Some("desktop".to_owned())).as_deref(),
            Some("a2a-remote")
        );
    }
}
