//! Tauri IPC entrypoint for `gap_execute` and Desktop Ed25519 approval signing.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

use gap_core::ids::{IdempotencyKey, TaskId, TenantScope};
use gap_core::traits::{GraphqlEngine, GraphqlRequest, GraphqlResponse};
use gap_exec::mutate::{ApprovalDecisionOutcome, PendingApproval};
use gap_proto::ngc::v1::ApprovalProof;
use gap_store::TaskStore;
use serde_json::{Map as JsonMap, Value as JsonValue};

use crate::gap_gateway::caller_ctx::{OmniCallerCtx, omni_tenant_id, scope_caller_ctx};
use crate::gap_gateway::engine::OmniGapEngine;

/// Execute a GAP-QL document in-process against [`OmniGapEngine`] under an explicit [`OmniCallerCtx`].
#[allow(clippy::too_many_arguments)]
pub async fn execute_gap_graphql(
    engine: &OmniGapEngine,
    caller: OmniCallerCtx,
    is_agent: bool,
    query: Option<String>,
    operation_name: Option<String>,
    variables: Option<JsonMap<String, JsonValue>>,
    extensions: Option<JsonMap<String, JsonValue>>,
    idempotency_key: Option<String>,
) -> GraphqlResponse {
    let mut ctx = engine.build_request_context(&caller, is_agent);
    if let Some(raw_key) = idempotency_key.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(key) = IdempotencyKey::new(raw_key) {
            ctx.idempotency_key = Some(key);
        }
    }

    let req = GraphqlRequest {
        query,
        operation_name,
        variables: variables.unwrap_or_default(),
        extensions: extensions.unwrap_or_default(),
    };

    scope_caller_ctx(caller, engine.execute(&ctx, req)).await
}

/// Sign an Ed25519 [`ApprovalProof`] for a pending `ApprovalRequired` task from a trusted Desktop user,
/// returning `(Some(proof), pending_idempotency_key)` when approved or `(None, pending_idempotency_key)` when denied.
pub fn decide_pending_approval_desktop(
    engine: &OmniGapEngine,
    task_id_str: &str,
    expected_approval_id: Option<&str>,
    approve: bool,
    note: Option<&str>,
) -> Result<(Option<ApprovalProof>, Option<String>), String> {
    let task_id = task_id_str
        .trim()
        .parse::<TaskId>()
        .map_err(|_| format!("invalid approval task_id `{}`", task_id_str))?;
    let tenant = TenantScope::new(omni_tenant_id());

    let mut pending_idem_key: Option<String> = None;
    if let Some(rec) = engine
        .stores()
        .tasks
        .get_task(&tenant, task_id)
        .map_err(|e| format!("failed to read task `{}`: {}", task_id_str, e))?
    {
        if let Ok(pending) = serde_json::from_str::<PendingApproval>(&rec.payload_json) {
            if let Some(expected_id) = expected_approval_id.map(str::trim).filter(|s| !s.is_empty()) {
                if pending.approval_id.to_string() != expected_id {
                    return Err(format!(
                        "approvalId `{}` does not match pending approval `{}` for task `{}`",
                        expected_id, pending.approval_id, task_id
                    ));
                }
            }
            if !pending.idempotency_key.trim().is_empty() {
                pending_idem_key = Some(pending.idempotency_key);
            }
        }
    }

    match engine
        .approval_gate()
        .decide_approval(&tenant, task_id, "desktop", approve, note)
        .map_err(|e| e.to_string())?
    {
        ApprovalDecisionOutcome::Approved { proof, .. } => Ok((Some(proof), pending_idem_key)),
        ApprovalDecisionOutcome::Rejected { .. } => Ok((None, pending_idem_key)),
    }
}

/// Unified Desktop Tauri IPC entrypoint (`gap_execute`) executing all GAP-QL queries, mutations,
/// introspection, task actions, and approvals under `OmniCallerCtx::desktop()`.
#[tauri::command]
pub async fn gap_execute(
    engine: tauri::State<'_, Arc<OmniGapEngine>>,
    query: Option<String>,
    operation_name: Option<String>,
    variables: Option<JsonMap<String, JsonValue>>,
    extensions: Option<JsonMap<String, JsonValue>>,
    idempotency_key: Option<String>,
) -> Result<JsonValue, String> {
    let resp = execute_gap_graphql(
        engine.inner(),
        OmniCallerCtx::desktop(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        false,
        query,
        operation_name,
        variables,
        extensions,
        idempotency_key,
    )
    .await;

    serde_json::to_value(resp).map_err(|e| format!("Failed to serialize GAP response: {}", e))
}
